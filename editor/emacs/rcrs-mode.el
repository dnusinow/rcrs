;;; rcrs-mode.el --- Edit and evaluate rcrs source -*- lexical-binding: t; -*-

;; Copyright (c) 2026 David Nusinow
;; SPDX-License-Identifier: BSD-3-Clause
;; Version: 0.1.0
;; Package-Requires: ((emacs "29.1"))
;; Keywords: languages, processes

;;; Commentary:
;; Major mode, inferior Comint shell, and Eglot contact for rcrs.
;; See README.md in the distribution for setup.

;;; Code:

(require 'cl-lib)
(require 'comint)
(require 'imenu)
(require 'json)
(require 'project)
(require 'subr-x)

(defgroup rcrs nil "Editing and evaluating rcrs source." :group 'languages)

(defcustom rcrs-program "rcrs"
  "Executable used for checking source, the inferior shell, and Eglot."
  :type 'string)

(defcustom rcrs-dialect 'plan9port
  "Dialect used by this project."
  :type '(choice (const plan9port) (const rakitzis))
  :safe (lambda (value) (memq value '(plan9port rakitzis))))

(defcustom rcrs-rc-compat nil
  "When non-nil, use classic rc syntax."
  :type 'boolean :safe #'booleanp)

(defcustom rcrs-inferior-startup-file nil
  "Optional file to source when explicitly starting an inferior rcrs."
  :type '(choice (const nil) file))

(defcustom rcrs-indent-offset 4
  "Number of columns to indent inside a group or list."
  :type 'integer :safe #'natnump)

(defun rcrs--argv (&rest arguments)
  (unless (memq rcrs-dialect '(plan9port rakitzis))
    (user-error "Unknown rcrs dialect %S" rcrs-dialect))
  (cons (or (executable-find rcrs-program)
            (user-error "Cannot find %s. Set rcrs-program to the rcrs executable" rcrs-program))
        (append (list (format "--dialect=%s" rcrs-dialect)
                      (if rcrs-rc-compat "--rc-compat" "--structured-data"))
                arguments)))

(defvar rcrs-mode-syntax-table
  (let ((table (make-syntax-table)))
    (dolist (ch '(?# ?' ?\" ?` ?\\ ?$ ?^ ?| ?& ?\; ?< ?> ?=))
      (modify-syntax-entry ch "." table))
    (modify-syntax-entry ?_ "_" table)
    (modify-syntax-entry ?\n "> b" table)
    table))

(defconst rcrs--word "[^ \t\r\n;{}()&|^=<>`$']+")
(defconst rcrs--variable "[[:alnum:]_*[:nonascii:]]+")
(defconst rcrs--quote-syntax (string-to-syntax "\"'"))
(defconst rcrs--fence-syntax (string-to-syntax "|"))
(defconst rcrs--comment-syntax (string-to-syntax "< b"))

(defun rcrs--face (start end face)
  (when (< start end)
    (put-text-property start end 'rcrs-face face)))

(defun rcrs--read-quote ()
  "Read the rc quote at point and install its syntactic delimiters."
  (let ((start (point)) end)
    (put-text-property start (1+ start) 'syntax-table rcrs--quote-syntax)
    (forward-char)
    (while (and (not end) (search-forward "'" nil 'move))
      (if (eq (char-after) ?')
          (forward-char)
        (setq end (point))
        (put-text-property (1- end) end 'syntax-table rcrs--quote-syntax)))
    (put-text-property start (point) 'syntax-multiline t)
    (when end
      (replace-regexp-in-string "''" "'" (buffer-substring-no-properties (1+ start) (1- end)) t t))))

(defun rcrs--read-variable ()
  "Fontify an rc expansion beginning with a dollar sign."
  (let ((start (point)))
    (forward-char)
    (cond
     ((or (memq (char-after) '(?# ?\"))
          (and (eq rcrs-dialect 'rakitzis) (eq (char-after) ?^)))
      (forward-char)))
    (rcrs--face start (point) 'font-lock-builtin-face)
    (let ((name-start (point)))
      (cond ((eq (char-after) ?') (rcrs--read-quote))
            ((looking-at rcrs--variable) (goto-char (match-end 0))))
      (rcrs--face name-start (point) 'font-lock-variable-name-face))))

(defun rcrs--heredoc (markers)
  "Read the successive heredocs described by MARKERS after a newline."
  (let ((start (1- (point))) finish)
    (dolist (marker markers)
      (let* ((body-start (point))
             (found (re-search-forward (concat "^" (regexp-quote (car marker)) "$") nil 'move))
             (body-end (if found (line-beginning-position) (point-max))))
        (when (not (cdr marker))
          (save-excursion
            (goto-char body-start)
            (while (re-search-forward "\\(?:\\$\\$\\|\\$[[:alnum:]_*[:nonascii:]]+\\)" body-end t)
              (unless (eq (char-after (1+ (match-beginning 0))) ?$)
                (rcrs--face (match-beginning 0) (match-end 0) 'font-lock-variable-name-face)))))
        (setq finish found)
        (when (and found (eq (char-after) ?\n)) (forward-char))))
    (put-text-property start (1+ start) 'syntax-table rcrs--fence-syntax)
    (when (and finish (> (1- (point)) start))
      (put-text-property (1- (point)) (point) 'syntax-table rcrs--fence-syntax))
    (put-text-property start (point) 'syntax-multiline t)
    (put-text-property start (point) 'rcrs-heredoc t)))

(defun rcrs--propertize (start end)
  "Scan lexical context from checkpoint START through END."
  (save-excursion
    (with-silent-modifications
      (remove-text-properties start end
                              '(syntax-table nil syntax-multiline nil rcrs-face nil
                                rcrs-checkpoint nil rcrs-function nil rcrs-heredoc nil))
      (goto-char start)
      (let ((state 'command) stack here marker function names)
        (while (< (point) end)
          (let ((start (point)) (ch (char-after)))
            (cond
             ((memq ch '(?\s ?\t ?\r)) (forward-char))
             ((looking-at "\\\\\n") (forward-char 2))
             ((eq ch ?\n)
              (forward-char)
              (when here (rcrs--heredoc (nreverse here)) (setq here nil))
              (setq state 'command marker nil names nil)
              (when (and (not stack) (eq (char-before) ?\n)
                         (not (get-text-property (1- (point)) 'rcrs-heredoc)))
                (put-text-property (1- (point)) (point) 'rcrs-checkpoint t)))
             ((eq ch ?#)
              (put-text-property start (1+ start) 'syntax-table rcrs--comment-syntax)
              (end-of-line))
             ((looking-at "<<")
              (if (looking-at "<<<")
                  (forward-char (if (and rcrs-rc-compat (eq rcrs-dialect 'plan9port)) 2 3))
                (forward-char 2)
                (setq marker t))
              (when (looking-at "\\[[0-9]+\\(=[0-9]*\\)?\\]")
                (when (match-beginning 1) (setq marker nil))
                (goto-char (match-end 0)))
              (rcrs--face start (point) 'font-lock-builtin-face))
             ((eq ch ?$)
              (rcrs--read-variable)
              (setq state (if (eq state 'command) 'argument state) marker nil))
             ((or (eq ch ?') (and (not (memq ch '(?! ?@))) (looking-at rcrs--word)))
              (let* ((quote-word (eq ch ?'))
                     (word (if quote-word
                               (rcrs--read-quote)
                             (let ((end (match-end 0)))
                               (when (and (eq (char-after end) ?\n) (eq (char-before end) ?\\))
                                 (cl-decf end))
                               (goto-char end)
                               (buffer-substring-no-properties start end))))
                     (end (point)))
                (cond
                 (marker
                  (unless (or (not word) (memq (char-after) '(?$ ?^ ?' ?`)))
                    (push (cons word quote-word) here))
                  (setq marker nil))
                 ((eq state 'fn)
                  (when (and word (memq (or (char-after) 0) '(0 ?\s ?\t ?\n ?\r ?{ ?= ?\;)))
                    (push (cons word start) names)
                    (rcrs--face start end 'font-lock-function-name-face)))
                 ((and (memq state '(argument value list)) (not quote-word) (not rcrs-rc-compat)
                       (equal word "lam") (eq (char-after) ?{))
                  (rcrs--face start end 'font-lock-keyword-face)
                  (setq state 'block-value))
                 ((and (not quote-word) (not rcrs-rc-compat)
                       (member word '("*" "*_")) (eq (char-after) ?{))
                  (rcrs--face start end 'font-lock-builtin-face)
                  (setq state 'block-value))
                 ((and (eq state 'command) (looking-at "[ \t\r]*="))
                  (rcrs--face start end 'font-lock-variable-name-face))
                 ((and (not quote-word) (eq state 'command) (not rcrs-rc-compat)
                       (or (member word '("namespace" "import" "export"))
                           (string-prefix-p "rcrs:" word)
                           (string-prefix-p ":" word)))
                  (rcrs--face start end 'font-lock-builtin-face)
                  (setq state 'argument))
                 ((and (not quote-word) (eq state 'command) (equal word "fn"))
                  (rcrs--face start end 'font-lock-keyword-face)
                  (setq function start names nil state 'fn))
                 ((and (not quote-word)
                       (or (and (eq state 'command)
                                (or (member word '("if" "for" "while" "switch" "case"))
                                    (and (equal word "else") (or (not rcrs-rc-compat)
                                                                 (eq rcrs-dialect 'rakitzis)))))
                           (and (eq state 'condition) (equal word "not") (not (and rcrs-rc-compat
                                                                                  (eq rcrs-dialect 'rakitzis))))
                           (and (eq state 'for-list) (equal word "in"))))
                  (rcrs--face start end 'font-lock-keyword-face)
                  (setq state (cond ((member word '("if" "while")) 'condition)
                                    ((equal word "for") 'for-header)
                                    ((member word '("else" "not")) 'command)
                                    ((equal word "in") 'for-list)
                                    (t 'argument))))
                 ((eq state 'for-list) nil)
                 ((eq state 'list) nil)
                 ((eq state 'value) (setq state 'command))
                 (t (setq state 'argument)))))
             ((and (not rcrs-rc-compat) (looking-at "|>"))
              (forward-char 2)
              (rcrs--face start (point) 'font-lock-builtin-face)
              (setq state 'command names nil))
             ((memq ch '(?\; ?| ?& ?! ?@))
              (forward-char)
              (setq state 'command names nil))
             ((eq ch ?=)
              (when (and (not rcrs-rc-compat) (eq state 'fn) names)
                (put-text-property start (1+ start) 'rcrs-function (cons function (nreverse names))))
              (forward-char)
              (setq state 'value names nil))
             ((eq ch ?`) (forward-char) (setq state 'block-value))
             ((eq ch ?{)
              (let ((dictionary (and (not rcrs-rc-compat) (looking-at "{{")
                                     (not (memq state '(fn command condition))))))
                (when (and (eq state 'fn) names)
                  (put-text-property start (1+ start) 'rcrs-function (cons function (nreverse names))))
                (push (cond (dictionary 'dictionary)
                            ((eq state 'block-value) 'value-block)
                            (t 'group)) stack)
                (forward-char (if dictionary 2 1))
                (when dictionary (rcrs--face start (point) 'font-lock-builtin-face))
                (setq state (if dictionary 'list 'command) names nil)))
             ((eq ch ?\()
              (push (if (memq state '(condition for-header)) 'condition 'list) stack)
              (setq state (pcase state ('condition 'command) ('for-header 'for-list) (_ 'list)))
              (forward-char))
             ((memq ch '(?} ?\)))
              (let ((form (pop stack)))
                (forward-char)
                (when (and (eq form 'dictionary) (eq (char-after) ?}))
                  (forward-char) (rcrs--face start (point) 'font-lock-builtin-face))
                (setq state (cond
                             ((memq (car stack) '(list dictionary)) 'list)
                             ((memq form '(condition dictionary list group value-block)) 'command)
                             (t 'argument)))))
             (t (forward-char)))))))))

(defun rcrs--extend-syntax (start end)
  "Start at the last neutral command boundary and extend through affected text."
  (save-restriction
    (widen)
    (let ((restart start))
      (while (and (> restart (point-min))
                  (not (and (eq (char-before restart) ?\n)
                            (get-text-property (1- restart) 'rcrs-checkpoint))))
        (setq restart (previous-single-property-change restart 'rcrs-checkpoint nil (point-min))))
      (unless (and (= restart start) (= end (point-max)))
        (cons restart (point-max))))))

(defun rcrs--font-lock-token (limit)
  (let ((position (point)) face)
    (while (and (< position limit) (not (setq face (get-text-property position 'rcrs-face))))
      (setq position (next-single-property-change position 'rcrs-face nil limit)))
    (when face
      (let ((end (next-single-property-change position 'rcrs-face nil limit)))
        (set-match-data (list position end))
        (goto-char end)
        t))))

(defun rcrs--functions ()
  (syntax-propertize (point-max))
  (let ((position (point-min)) functions)
    (while (< position (point-max))
      (when-let* ((data (get-text-property position 'rcrs-function)))
        (push (list (car data) position (cdr data)) functions))
      (setq position (next-single-property-change position 'rcrs-function nil (point-max))))
    (nreverse functions)))

(defun rcrs--imenu ()
  (save-restriction
    (widen)
    (cl-loop for (_ _ names) in (rcrs--functions)
             append (mapcar (lambda (name) (cons (car name) (copy-marker (cdr name)))) names))))

(defun rcrs--defun-bounds ()
  (let ((at (point)))
    (cl-loop for (start brace _) in (reverse (rcrs--functions))
             when (and (<= start at)
                       (let ((end (ignore-errors (scan-sexps brace 1))))
                         (and end (<= at end))))
             return (cons start (scan-sexps brace 1)))))

(defun rcrs--beginning-of-defun (&optional count)
  (let* ((starts (mapcar #'car (rcrs--functions)))
         (count (or count 1))
         (targets (if (> count 0)
                      (reverse (seq-filter (lambda (pos) (< pos (point))) starts))
                    (seq-filter (lambda (pos) (> pos (point))) starts))))
    (when-let* ((target (nth (1- (abs count)) targets)))
      (goto-char target) t)))

(defun rcrs--end-of-defun ()
  (when-let* ((bounds (rcrs--defun-bounds)))
    (goto-char (cdr bounds)) t))

(defun rcrs-indent-line ()
  "Indent a line according to its enclosing group."
  (interactive)
  (save-excursion
    (back-to-indentation)
    (let ((state (syntax-ppss)))
      (unless (or (nth 3 state) (get-text-property (point) 'rcrs-heredoc))
        (let ((depth (max 0 (- (car state) (if (memq (char-after) '(?} ?\))) 1 0)))))
          (indent-line-to (* depth rcrs-indent-offset)))))))

;;;###autoload
(define-derived-mode rcrs-mode prog-mode "rcrs"
  "Major mode for editing rcrs source."
  :syntax-table rcrs-mode-syntax-table
  (setq-local comment-start "# "
              comment-start-skip "#+[ \t]*"
              syntax-propertize-function #'rcrs--propertize
              font-lock-defaults '(((rcrs--font-lock-token (0 (get-text-property (match-beginning 0) 'rcrs-face) t))))
              imenu-create-index-function #'rcrs--imenu
              beginning-of-defun-function #'rcrs--beginning-of-defun
              end-of-defun-function #'rcrs--end-of-defun
              indent-line-function #'rcrs-indent-line)
  (add-hook 'syntax-propertize-extend-region-functions #'rcrs--extend-syntax nil t))

;;;###autoload
(add-to-list 'auto-mode-alist '("\\.rcrs\\'\\|/rcrc\\'\\|/rcrs/rc\\'" . rcrs-mode))
;;;###autoload
(add-to-list 'interpreter-mode-alist '("rcrs" . rcrs-mode))

;;; Inferior shell

(defvar rcrs--sessions (make-hash-table :test #'equal))
(defvar-local rcrs--selected-shell nil)
(defvar-local rcrs--shell-state nil)
(defvar-local rcrs--shell-generation 0)
(defvar-local rcrs--shell-profile nil)
(defvar-local rcrs--prompt-prefix nil)
(defvar-local rcrs--prompt-fragment "")
(defvar-local rcrs--pending-send nil)
(defvar-local rcrs--diagnostic-overlay nil)
(defvar rcrs--evaluating-source nil)

(define-derived-mode rcrs-inferior-mode comint-mode "Inferior rcrs"
  "Comint interaction with an rcrs session."
  (setq-local comint-input-sender #'rcrs--shell-input
              comint-process-echoes nil
              comint-prompt-regexp "^rcrs\\(?:\\.\\.\\.\\)?> "
              comint-input-autoexpand nil)
  (setq-local mode-line-process
              '(" " (:eval (format "[%s]" (or rcrs--shell-state 'starting))))))

(defun rcrs--root ()
  (let* ((project (project-current))
         (root (if project (project-root project) default-directory)))
    (when (file-remote-p root)
      (user-error "The rcrs inferior shell supports local directories"))
    (file-name-as-directory (file-truename root))))

(defun rcrs--prompt-marker (prefix state)
  (concat prefix (if (eq state 'ready) "P>" "C>")))

(defun rcrs--quote (source)
  (concat "'" (replace-regexp-in-string "'" "''" source t t) "'"))

(defun rcrs--shell-input (process text)
  (cl-incf rcrs--shell-generation)
  (setq rcrs--shell-state 'busy)
  (process-send-string
   process (concat (if rcrs--evaluating-source
                       (concat "builtin eval " (rcrs--quote text))
                     text)
                   "\n")))

(defun rcrs--marker-fragment (text markers)
  "Return the length of a trailing partial marker in TEXT."
  (let ((length (min (length text) (1- (length (car markers))))))
    (while (and (> length 0)
                (not (cl-some (lambda (marker)
                                (string-prefix-p (substring text (- length)) marker))
                              markers)))
      (cl-decf length))
    length))

(defun rcrs--shell-filter (process text)
  (when (buffer-live-p (process-buffer process))
    (with-current-buffer (process-buffer process)
      (let* ((primary (rcrs--prompt-marker rcrs--prompt-prefix 'ready))
             (continuation (rcrs--prompt-marker rcrs--prompt-prefix 'continuation))
             (markers (list primary continuation))
             (input (concat rcrs--prompt-fragment text))
             (tail (rcrs--marker-fragment input markers))
             (visible (substring input 0 (- (length input) tail)))
             (regex (regexp-opt markers))
             (start 0) parts)
        (setq rcrs--prompt-fragment (substring input (- (length input) tail)))
        (while (string-match regex visible start)
          (let* ((ready (equal (match-string 0 visible) primary))
                 (before (substring visible start (match-beginning 0))))
            (push before parts)
            ;; Prompts may follow output which did not end in a newline.
            (unless (if (string-empty-p before)
                        (and (= start 0)
                             (save-excursion
                               (goto-char (process-mark process))
                               (bolp)))
                      (string-suffix-p "\n" before))
              (push "\n" parts))
            (push (if ready "rcrs> " "rcrs...> ") parts)
            (setq rcrs--shell-state (if ready 'ready 'continuation)
                  start (match-end 0))))
        (push (substring visible start) parts)
        (comint-output-filter process (apply #'concat (nreverse parts)))
        (force-mode-line-update)))))

(defun rcrs--shell-sentinel (process event)
  (when (and (buffer-live-p (process-buffer process)) (not (process-live-p process)))
    (with-current-buffer (process-buffer process)
      (setq rcrs--shell-state 'exited)
      (unless (string-empty-p rcrs--prompt-fragment)
        (comint-output-filter process rcrs--prompt-fragment)
        (setq rcrs--prompt-fragment ""))
      (force-mode-line-update)))
  (internal-default-process-sentinel process event))

(defun rcrs--destination ()
  (or (and (buffer-live-p rcrs--selected-shell) rcrs--selected-shell)
      (and (derived-mode-p 'rcrs-inferior-mode) (current-buffer))
      (gethash (cons (rcrs--root) "default") rcrs--sessions)))

(defun rcrs--start-shell (root name)
  (let* ((profile (rcrs--argv))
         (dialect rcrs-dialect)
         (compat rcrs-rc-compat)
         (startup (and rcrs-inferior-startup-file
                       (expand-file-name rcrs-inferior-startup-file root)))
         (buffer (generate-new-buffer
                  (format "*rcrs:%s:%s*" (file-name-nondirectory (directory-file-name root)) name)))
         (prefix (format "__rcrs_%x_%x__" (emacs-pid) (random most-positive-fixnum))))
    (condition-case error-data
        (with-current-buffer buffer
          (setq default-directory (file-name-as-directory root))
          (rcrs-inferior-mode)
          (setq-local rcrs-program (car profile)
                      rcrs-dialect dialect
                      rcrs-rc-compat compat
                      rcrs-inferior-startup-file startup)
          (setq rcrs--shell-profile profile
                rcrs--prompt-prefix prefix
                rcrs--shell-state 'starting)
          (let ((process-connection-type nil)
                (process-environment (copy-sequence process-environment))
                (coding-system-for-read 'utf-8-unix)
                (coding-system-for-write 'utf-8-unix))
            (setenv "RCRS_TERMINAL_INTEGRATION" "0")
            (setenv "RCRS_HISTORY_PERSIST" "0")
            (setenv "NO_COLOR" "1")
            (apply #'make-comint-in-buffer "rcrs" buffer (car profile) nil
                   (append (cdr profile) '("-p" "-i"))))
          (let ((process (get-buffer-process buffer)))
            (set-process-query-on-exit-flag process nil)
            (set-process-filter process #'rcrs--shell-filter)
            (set-process-sentinel process #'rcrs--shell-sentinel)
            (process-send-string
             process
             (format "%sprompt=(%s %s)\n"
                     (if startup (concat "builtin . " (rcrs--quote startup) "; ") "")
                     (rcrs--quote (rcrs--prompt-marker prefix 'ready))
                     (rcrs--quote (rcrs--prompt-marker prefix 'continuation)))))
          (puthash (cons root name) buffer rcrs--sessions)
          buffer)
      (error (kill-buffer buffer) (signal (car error-data) (cdr error-data))))))

;;;###autoload
(defun rcrs-run-shell (&optional name)
  "Show the default shell, or start it.  With a prefix, select a named NAME."
  (interactive
   (list (and current-prefix-arg
              (read-string "rcrs session name: " nil nil "default"))))
  (let* ((root (rcrs--root))
         (name (or name "default"))
         (buffer (if (string= name "default")
                     (rcrs--destination)
                   (gethash (cons root name) rcrs--sessions))))
    (unless (and (buffer-live-p buffer) (comint-check-proc buffer))
      (setq buffer (rcrs--start-shell root name)))
    (setq rcrs--selected-shell buffer)
    (pop-to-buffer buffer)))

(defun rcrs-select-shell ()
  "Select a live inferior rcrs for the current source buffer."
  (interactive)
  (let ((buffers (cl-loop for buffer being the hash-values of rcrs--sessions
                          when (and (buffer-live-p buffer) (comint-check-proc buffer))
                          collect (buffer-name buffer))))
    (unless buffers (user-error "Start a shell with M-x rcrs-run-shell"))
    (setq rcrs--selected-shell
          (get-buffer (completing-read "Send rcrs source to: " buffers nil t)))))

(defun rcrs-switch-to-shell ()
  "Show the inferior shell associated with this buffer."
  (interactive)
  (if-let* ((buffer (rcrs--destination))
            ((comint-check-proc buffer)))
      (pop-to-buffer buffer)
    (when (y-or-n-p "Start an inferior rcrs? ") (rcrs-run-shell))))

(defun rcrs-restart-shell ()
  "Replace the associated live shell after confirmation."
  (interactive)
  (let ((buffer (rcrs--destination)) key)
    (when (buffer-live-p buffer)
      (maphash (lambda (candidate value) (when (eq value buffer) (setq key candidate)))
               rcrs--sessions)
      (when (comint-check-proc buffer)
        (unless (yes-or-no-p (format "Replace %s and discard its shell state? " (buffer-name buffer)))
          (user-error "Shell kept"))
        (delete-process (get-buffer-process buffer))))
    (setq rcrs--selected-shell (rcrs--start-shell (or (car key) (rcrs--root))
                                                  (or (cdr key) "default")))
    (pop-to-buffer rcrs--selected-shell)))

(defun rcrs--shell-idle-p (buffer)
  (and (buffer-live-p buffer) (comint-check-proc buffer)
       (with-current-buffer buffer
         (and (eq rcrs--shell-state 'ready)
              (= (process-mark (get-buffer-process buffer)) (point-max))))))

(defun rcrs--diagnostic (text source begin data)
  (let* ((diagnostic (car data))
         (byte (or (alist-get 'start (alist-get 'range diagnostic)) 0))
         (bytes (encode-coding-string text 'utf-8-unix))
         (chars (length (decode-coding-string (substring bytes 0 (min byte (length bytes)))
                                             'utf-8-unix)))
         (position (+ begin chars))
         (reason (or (alist-get 'message diagnostic) "Invalid syntax")))
    (with-current-buffer source
      (save-restriction
        (widen)
        (save-excursion
          (goto-char (min position (point-max)))
          (when (overlayp rcrs--diagnostic-overlay) (delete-overlay rcrs--diagnostic-overlay))
          (setq rcrs--diagnostic-overlay
                (make-overlay (if (= (point) (point-max)) (max (point-min) (1- (point))) (point))
                              (min (1+ (point)) (point-max))))
          (overlay-put rcrs--diagnostic-overlay 'face 'error)
          (overlay-put rcrs--diagnostic-overlay 'evaporate t)
          (overlay-put rcrs--diagnostic-overlay 'help-echo reason)
          (message "rcrs %s:%d:%d: %s" (buffer-name source)
                   (line-number-at-pos nil t)
                   (1+ (current-column)) reason))))))

(defun rcrs--inspect-send (process _event)
  "Send checked source when PROCESS has exited successfully."
  (when (memq (process-status process) '(exit signal))
    (pcase-let* ((`(,source ,tick ,begin ,text ,shell ,generation ,profile)
                  (process-get process 'rcrs-snapshot))
                 (output (process-buffer process))
                 (errors (process-get process 'rcrs-errors)))
      (unwind-protect
          (progn
            (when (buffer-live-p shell)
              (with-current-buffer shell
                (when (eq rcrs--pending-send process) (setq rcrs--pending-send nil))))
            (cond
             ((not (and (buffer-live-p source)
                        (with-current-buffer source
                          (and (= tick (buffer-chars-modified-tick))
                               (eq (rcrs--destination) shell)
                               (equal profile (ignore-errors (rcrs--argv)))))))
              (message "rcrs source or destination changed during analysis. Send again to retry."))
             ((and (eq (process-status process) 'exit) (= (process-exit-status process) 1))
              (let ((diagnostics
                     (with-current-buffer output
                       (goto-char (point-min))
                       (ignore-errors
                         (alist-get 'diagnostics (json-parse-buffer :object-type 'alist :array-type 'list))))))
                (if diagnostics
                    (rcrs--diagnostic text source begin diagnostics)
                  (message "rcrs analysis failed to return diagnostics"))))
             ((not (and (eq (process-status process) 'exit) (zerop (process-exit-status process))))
              (message "rcrs analysis failed: %s"
                       (with-current-buffer errors
                         (string-trim (buffer-substring-no-properties (point-min) (point-max))))))
             ((not (and (rcrs--shell-idle-p shell)
                        (with-current-buffer shell (= generation rcrs--shell-generation))))
              (message "rcrs shell changed during analysis. Send again at its next prompt."))
             (t
              (with-current-buffer source
                (when (overlayp rcrs--diagnostic-overlay) (delete-overlay rcrs--diagnostic-overlay)))
              (with-current-buffer shell
                (let ((rcrs--evaluating-source t))
                  (save-excursion
                    (goto-char (point-max))
                    (insert text)
                    (comint-send-input nil t))))
              (message "Sent rcrs source to %s" (buffer-name shell)))))
        (when (buffer-live-p output) (kill-buffer output))
        (when (buffer-live-p errors) (kill-buffer errors))))))

(defun rcrs--send (begin end)
  (let* ((shell (rcrs--destination))
         (profile (rcrs--argv))
         (text (buffer-substring-no-properties begin end))
         (source (current-buffer))
         (tick (buffer-chars-modified-tick)))
    (unless (and (buffer-live-p shell) (comint-check-proc shell))
      (user-error "Start an inferior shell with M-x rcrs-run-shell"))
    (unless (equal profile (buffer-local-value 'rcrs--shell-profile shell))
      (user-error "Shell settings differ. Use M-x rcrs-restart-shell or select a matching shell"))
    (unless (and (rcrs--shell-idle-p shell)
                 (not (buffer-local-value 'rcrs--pending-send shell)))
      (user-error "Wait for %s to reach its prompt, or restart it explicitly" (buffer-name shell)))
    (when (string-empty-p (string-trim text)) (user-error "No rcrs source to send"))
    (when (string-match-p "\0" text) (user-error "rcrs source contains a NUL byte"))
    (let ((output (generate-new-buffer " *rcrs-analysis*"))
          (errors (generate-new-buffer " *rcrs-analysis-errors*"))
          process)
      (condition-case error-data
          (progn
            (setq process (make-process :name "rcrs-analysis" :buffer output :stderr errors
                                        :command (append profile '("--analyze" "-"))
                                        :connection-type 'pipe :coding 'utf-8-unix
                                        :noquery t :sentinel #'rcrs--inspect-send))
            (process-put process 'rcrs-errors errors)
            (process-put process 'rcrs-snapshot
                         (list source tick begin text shell
                               (buffer-local-value 'rcrs--shell-generation shell) profile))
            (with-current-buffer shell (setq rcrs--pending-send process))
            (process-send-string process text)
            (process-send-eof process)
            (message "Checking rcrs source for %s" (buffer-name shell))
            process)
        (error
         (when (process-live-p process) (delete-process process))
         (when (buffer-live-p output) (kill-buffer output))
         (when (buffer-live-p errors) (kill-buffer errors))
         (signal (car error-data) (cdr error-data)))))))

(defun rcrs-send-region (begin end)
  "Check and send the source region between BEGIN and END."
  (interactive
   (if (use-region-p)
       (list (region-beginning) (region-end))
     (user-error "Select a region of rcrs source")))
  (rcrs--send begin end))

(defun rcrs-send-defun ()
  "Check and send the named function at point."
  (interactive)
  (let ((bounds (or (rcrs--defun-bounds) (user-error "Point is not in a complete rcrs function"))))
    (rcrs--send (car bounds) (cdr bounds))))

(defun rcrs-send-buffer ()
  "Check and send the entire source buffer."
  (interactive)
  (save-restriction (widen) (rcrs--send (point-min) (point-max))))

(defun rcrs-send-region-or-defun ()
  "Send the active region or the named function at point."
  (interactive)
  (if (use-region-p)
      (rcrs-send-region (region-beginning) (region-end))
    (rcrs-send-defun)))

(define-key rcrs-mode-map (kbd "C-c C-z") #'rcrs-switch-to-shell)
(define-key rcrs-mode-map (kbd "C-c C-r") #'rcrs-send-region)
(define-key rcrs-mode-map (kbd "C-M-x") #'rcrs-send-defun)
(define-key rcrs-mode-map (kbd "C-c C-c") #'rcrs-send-region-or-defun)
(define-key rcrs-mode-map (kbd "C-c C-b") #'rcrs-send-buffer)

;;; Eglot

(defvar eglot-server-programs)

(defun rcrs--eglot-contact (&rest _)
  "Return the language server command for the source buffer."
  (rcrs--argv "--lsp"))

(defun rcrs--eglot-mode-entry-p (entry)
  (let ((key (car entry)))
    (or (eq key 'rcrs-mode)
        (and (listp key)
             (or (eq (car key) 'rcrs-mode)
                 (cl-some (lambda (mode)
                            (or (eq mode 'rcrs-mode)
                                (and (consp mode) (eq (car mode) 'rcrs-mode))))
                          key))))))

(with-eval-after-load 'eglot
  (unless (cl-some #'rcrs--eglot-mode-entry-p eglot-server-programs)
    (add-to-list 'eglot-server-programs '((rcrs-mode :language-id "rcrs") . rcrs--eglot-contact))))

(provide 'rcrs-mode)
;;; rcrs-mode.el ends here
