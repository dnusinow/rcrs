;;; rcrs-mode-tests.el --- Tests for rcrs-mode -*- lexical-binding: t; -*-
(require 'ert)
(require 'rcrs-mode)

(defun rcrs-test--point (text)
  (goto-char (point-min))
  (search-forward text)
  (match-beginning 0))

(ert-deftest rcrs-mode-lexical-highlighting-and-index ()
  (with-temp-buffer
    (insert "fn greet {\ncat <<'END'\nfn hidden { $ignored }\nEND\necho 'it''s # literal' name#part # comment\n}\nfn second { echo ok |> to rcrs $___private }\n")
    (rcrs-mode)
    (font-lock-ensure)
    (should (nth 3 (syntax-ppss (rcrs-test--point "hidden"))))
    (should (nth 3 (syntax-ppss (rcrs-test--point "# literal"))))
    (should-not (nth 4 (syntax-ppss (1+ (rcrs-test--point "#part")))))
    (should (nth 4 (syntax-ppss (1+ (rcrs-test--point "# comment")))))
    (should (eq (get-text-property (rcrs-test--point "|>") 'face) 'font-lock-builtin-face))
    (should (equal (mapcar #'car (rcrs--imenu)) '("greet" "second")))
    (goto-char (rcrs-test--point "echo 'it"))
    (pcase-let ((`(,start . ,end) (rcrs--defun-bounds)))
      (should (string-prefix-p "fn greet" (buffer-substring-no-properties start end))))))

(ert-deftest rcrs-mode-refontifies-after-heredoc-edit ()
  (with-temp-buffer
    (insert "cat <<END\nfn hidden { nope }\nWRONG\nfn shown { ok }\n")
    (rcrs-mode)
    (font-lock-ensure)
    (should (null (rcrs--imenu)))
    (rcrs-test--point "WRONG")
    (replace-match "END")
    (font-lock-ensure)
    (should (equal (mapcar #'car (rcrs--imenu)) '("shown")))
    (should (eq 'font-lock-function-name-face (get-text-property (rcrs-test--point "shown") 'face)))))

(ert-deftest rcrs-mode-distinguishes-dialects-and-native-forms ()
  (let ((source "echo {{x: {{a, b}}}}; :map lam{echo ok} *{$list} **{:get name $_private} ***{nope} |> :to rcrs
cat <<[0]END
$$cash $expanded
END
"))
    (with-temp-buffer
      (insert source)
      (rcrs-mode)
      (font-lock-ensure)
      (should (eq (get-text-property (rcrs-test--point "{{") 'face) 'font-lock-builtin-face))
      (should (eq (get-text-property (rcrs-test--point "lam") 'face) 'font-lock-keyword-face))
      (should (eq (get-text-property (rcrs-test--point "*{") 'face) 'font-lock-builtin-face))
      (should (eq (get-text-property (rcrs-test--point "**{") 'face) 'font-lock-builtin-face))
      (should-not (get-text-property (rcrs-test--point "***{") 'rcrs-face))
      (should (eq (get-text-property (1+ (rcrs-test--point "$_private")) 'face) 'font-lock-variable-name-face))
      (should (eq (get-text-property (rcrs-test--point "$expanded") 'face) 'font-lock-variable-name-face))
      (should (eq (get-text-property (rcrs-test--point "$$cash") 'face) 'font-lock-string-face)))
    (let ((rcrs-dialect 'rakitzis) (rcrs-rc-compat t))
      (with-temp-buffer
        (insert "echo $^joined; cat <<<'here string'
echo lam{echo ok} |> to rcrs
")
        (rcrs-mode)
        (font-lock-ensure)
        (should (eq (get-text-property (1+ (rcrs-test--point "$^")) 'face) 'font-lock-builtin-face))
        (should-not (get-text-property (rcrs-test--point "|>") 'rcrs-face))
        (should-not (get-text-property (rcrs-test--point "lam") 'rcrs-face))))))

(ert-deftest rcrs-mode-detects-file-and-interpreter ()
  (dolist (pair '(("/tmp/example.rcrs" . "") ("/tmp/rcrs/rc" . "")
                  ("/tmp/rcrc" . "") ("/tmp/example" . "#!/usr/bin/env rcrs\n")))
    (with-temp-buffer
      (setq buffer-file-name (car pair))
      (insert (cdr pair))
      (set-auto-mode)
      (should (eq major-mode 'rcrs-mode)))))


(defun rcrs-test--executable ()
  (or (getenv "RCRS_TEST_PROGRAM")
      (executable-find "rcrs")
      (ert-skip "Set RCRS_TEST_PROGRAM to run shell and Eglot tests")))

(defun rcrs-test--wait (predicate)
  (let ((deadline (+ (float-time) 5)))
    (while (and (not (funcall predicate)) (< (float-time) deadline))
      (accept-process-output nil 0.025))
    (should (funcall predicate))))

(defun rcrs-test--text-in (buffer text)
  (with-current-buffer buffer (string-match-p (regexp-quote text) (buffer-string))))

(defun rcrs-test--send (source shell text)
  (with-current-buffer source
    (erase-buffer)
    (insert text)
    (setq-local rcrs--selected-shell shell)
    (rcrs-send-buffer)))

(defun rcrs-test--wait-for-send (shell)
  (rcrs-test--wait
   (lambda ()
     (and (not (buffer-local-value 'rcrs--pending-send shell))
          (rcrs--shell-idle-p shell)))))

(ert-deftest rcrs-inferior-checks-and-sends-source-to-a-persistent-shell ()
  (let ((rcrs-program (rcrs-test--executable))
        (rcrs--sessions (make-hash-table :test #'equal))
        (root (make-temp-file "rcrs-emacs-" t))
        (source (generate-new-buffer " *rcrs-test-source*")) shell other)
    (unwind-protect
        (progn
          (with-current-buffer source (rcrs-mode))
          (setq shell (rcrs--start-shell root "first")
                other (rcrs--start-shell "/tmp/" "second"))
          (rcrs-test--wait-for-send shell)
          (rcrs-test--wait-for-send other)
          (rcrs-test--send
           source shell
           "item='café''s'; fn greet {\ncat <<'DOC'\nfrom the heredoc $item\nDOC\n}\ncd /\n")
          (rcrs-test--wait-for-send shell)
          (rcrs-test--send source shell "greet; printf 'value=%s\n' $item; pwd")
          (rcrs-test--wait-for-send shell)
          (should (rcrs-test--text-in shell "from the heredoc $item\nvalue=café's\n/\n"))
          (should-not (rcrs-test--text-in other "café"))
          (should-not (rcrs-test--text-in shell "__rcrs_"))
          (rcrs-test--send source shell "echo canceled-send")
          (with-current-buffer source (insert "; echo edited"))
          (rcrs-test--wait-for-send shell)
          (should-not (rcrs-test--text-in shell "canceled-send"))
          (rcrs-test--send source shell "echo '😀' )")
          (rcrs-test--wait-for-send shell)
          (with-current-buffer source
            (should (= (overlay-start rcrs--diagnostic-overlay) (rcrs-test--point ")"))))
          (rcrs-test--send source shell "head -n 1")
          (rcrs-test--wait (lambda () (and (not (buffer-local-value 'rcrs--pending-send shell))
                                          (not (rcrs--shell-idle-p shell)))))
          (with-current-buffer source (should-error (rcrs-send-buffer) :type 'user-error))
          (with-current-buffer shell
            (goto-char (point-max))
            (insert "read by the child")
            (comint-send-input))
          (rcrs-test--wait-for-send shell)
          (rcrs-test--send source shell "exit")
          (rcrs-test--wait (lambda () (not (comint-check-proc shell))))
          (with-current-buffer source (should-error (rcrs-send-buffer) :type 'user-error))
          (save-window-excursion
            (with-current-buffer source (rcrs-restart-shell))
            (let ((new (gethash (cons root "first") rcrs--sessions)))
              (unwind-protect
                  (progn
                    (should (and (buffer-live-p new) (not (eq new shell))))
                    (rcrs-test--wait-for-send new)
                    (should (rcrs-test--text-in shell "café")))
                (when (buffer-live-p new) (kill-buffer new))))))
      (dolist (buffer (list source shell other))
        (when (buffer-live-p buffer) (kill-buffer buffer)))
      (delete-directory root t))))

(ert-deftest rcrs-eglot-connects-with-the-rcrs-language-id ()
  (require 'eglot)
  (let* ((rcrs-program (rcrs-test--executable))
         (eglot-sync-connect t)
         (root (make-temp-file "rcrs-eglot-" t))
         (file (expand-file-name "rcrc" root))
         (library (expand-file-name "library.rcrs" root))
         buffer server)
    (unwind-protect
        (progn
          (with-temp-file library (insert "fn imported { echo from library }\n"))
          (with-temp-file file
            (insert "fn cd { builtin cd $* }\ncd /tmp\nbind emacs ctrl-o editor push-l\n. ./library.rcrs\nimported\n"))
          (setq buffer (find-file-noselect file))
          (with-current-buffer buffer
            (should (eq major-mode 'rcrs-mode))
            (call-interactively #'eglot)
            (setq server (eglot-current-server))
            (should server)
            (goto-char (1+ (rcrs-test--point "bind")))
            (let ((hover (jsonrpc-request server :textDocument/hover (eglot--TextDocumentPositionParams))))
              (should (string-match-p "bind MAP KEYS" (plist-get (plist-get hover :contents) :value))))
            (goto-char (rcrs-test--point "cd /tmp"))
            (let ((location (xref-item-location (car (xref-backend-definitions 'eglot "cd")))))
              (should (= 1 (xref-file-location-line location)))
              (should (= 3 (xref-file-location-column location))))
            (goto-char (line-end-position 2))
            (let ((completion
                   (jsonrpc-request server :textDocument/completion (eglot--TextDocumentPositionParams))))
              (should (seq-some (lambda (item) (equal (plist-get item :label) "push-line")) completion)))
            (goto-char (rcrs-test--point "imported"))
            (let ((location (xref-item-location (car (xref-backend-definitions 'eglot "imported")))))
              (should (file-equal-p library (xref-file-location-file location))))
            (goto-char (point-max))
            (let ((start (point)))
              (insert "echo '😀' )\n")
              (eglot--signal-textDocument/didChange)
              (flymake-start)
              (rcrs-test--wait (lambda () (flymake-diagnostics start (point-max))))
              (let ((diagnostic (car (flymake-diagnostics start (point-max)))))
                (should (equal (buffer-substring-no-properties (flymake-diagnostic-beg diagnostic)
                                                               (flymake-diagnostic-end diagnostic))
                               ")")))
              (delete-region start (point-max))
              (eglot--signal-textDocument/didChange)
              (flymake-start)
              (rcrs-test--wait (lambda () (null (flymake-diagnostics)))))))
      (when server (eglot-shutdown server))
      (when (buffer-live-p buffer) (kill-buffer buffer))
      (delete-directory root t))))

(provide 'rcrs-mode-tests)
