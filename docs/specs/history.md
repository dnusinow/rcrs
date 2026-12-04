# History

The interactive session records a complete accepted source unit at submission before evaluation. The [editor](line-editing.md) reads history for navigation and search. A recalled command becomes a copy in the edit buffer. Editing that copy leaves the stored entry intact.

## Behavior

- Store multiline source as one record with a timestamp and, when available, the working directory at submission. Include commands that run and fail. Skip blank input, canceled input, and input rejected by the parser. A session setting disables persistence, and a private mode suppresses recording for subsequent submissions.
- Use a versioned, framed file under `$XDG_STATE_HOME/rcrs/history`, falling back to `$HOME/.local/state/rcrs/history`. Create it with user-only permissions. Keep a bounded in-memory view and make retention configurable. Treat timestamps as metadata and use append order as the navigation order.
- Serialize append and compaction with an advisory lock on a separate lock file. Allocate each record under that lock. During compaction, write a replacement in the same directory and atomically rename it. Readers reopen by path after a replacement. Recover complete records before an interrupted final append. If storage fails, keep history in memory and report a concise diagnostic.
- Suggest an exact history prefix at the end of the editable buffer. Prefer the newest longer match in the current directory, then the newest match from all history. Right Arrow or Ctrl-F accepts the suggestion. Alt-Right or Alt-F accepts the next word. Accepting a suggestion edits the buffer.
- Provide previous/next navigation and a way to restore the draft from before navigation. Ctrl-R shows a searchable, newest-first list of distinct commands. Match case-insensitive fragments and preview multiline records in a single row. Refresh entries from other sessions at the prompt or when entering search. Enter loads the selection for editing and a separate Enter submits it. Escape or Ctrl-G restores the draft.
- Use Up and Down to move across logical lines in an active multiline draft. From the history boundary, capture the exact prefix through the cursor and browse only entries that start with it. Moving past the newest match restores the draft and its cursor.
- Bind `editor replay-next-history` to step through a sequence after recalling its first command. Each invocation submits the editable buffer and loads the next command from the same history snapshot.
- `rcrs --import-zsh-history FILE` reads plain and extended Zsh history as source text. Preserve multiline records and available timestamps. Import entries under the history lock, before existing entries and within the configured retention limit. Ignore records with a matching timestamp and source already present. Imported entries and legacy rcrs records have no directory metadata.

## Implementation and acceptance

1. Implement in-memory ordered history and submission hooks. Test multiline source, rejected and interrupted input, private mode, and draft restoration.
2. Add persistent storage, locking, retention and recovery. Test restart, a torn final write, two simultaneous writers, a writer racing compaction, and an unwritable state directory. Assert complete records and restrictive file permissions.
3. Exercise navigation and reverse search in pseudo-terminals. Confirm the selected record is copied exactly and typing or canceling during search preserves the draft.
4. Verify a directory-preferred history suggestion after restart, with a legacy journal present. Exercise whole and partial acceptance, and confirm that submitting a prefix leaves the suggested text out of the command.
5. Import a Zsh history file containing multiline source and a timestamp into existing rcrs history. Repeat the import and verify the source file and existing records are preserved.
