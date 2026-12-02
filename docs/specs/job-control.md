# Job control

The [core](core.md) owns child launch and wait events. The interactive session adds a job table and controls the terminal foreground process group. Script-visible `&`, `wait`, pipeline status and background PIDs follow the core dialect contracts.

## Behavior

- In an interactive shell with a controlling terminal, give each external job one process group, with all pipeline stages in that group. Coordinate group creation in both parent and child to handle scheduling races. Assign terminal ownership before an interactive foreground child can read. Restore default child dispositions for job-control signals.
- Track job ID, process group, command display, each member's state, and saved terminal modes where applicable. Derive running, stopped or done from member events. Reap children through one dispatcher so builtins and notifications consume the same state. Preserve wait results long enough for explicit waits.
- Provide `jobs`, `fg`, and `bg` with numeric job IDs and a current-job default. Foreground resume restores the job's terminal modes and ownership before continuation. Background resume leaves terminal ownership with the shell. Notify about stop and completion at a safe redraw boundary.
- On foreground exit, stop, or launch error, recover terminal ownership and shell terminal settings before resuming the editor. With no controlling terminal, disable terminal handoff. At interactive exit, warn once about stopped jobs; on confirmed exit, hang up and continue stopped jobs so they can process the signal.

## Implementation and acceptance

1. Add process groups and a lifecycle state machine. Unit-test mixed pipeline states, duplicate event handling, current-job selection, and partial launch failure cleanup.
2. Add terminal handoff and resume, then wire builtins and notification delivery to [line editing](line-editing.md).
3. In Linux and macOS pseudo-terminals, exercise Ctrl-Z → `bg` → `fg` → Ctrl-C, background reads that trigger SIGTTIN, a stopped multi-stage pipe, a job that changes terminal flags, and a job that exits during launch. Assert that the shell regains the terminal and that every completed child is reaped.
