import { spawn, type ChildProcessByStdio } from "node:child_process";
import { randomBytes } from "node:crypto";
import type { Readable, Writable } from "node:stream";
import type { Event, Pseudoterminal, TerminalDimensions } from "vscode";

export interface ConsoleOptions {
    executable: string;
    args: string[];
    cwd: string;
    startupFile?: string;
}

type Prompt = "ready" | "continuation";
type State = Prompt | "starting" | "busy" | "eof" | "closed";
type Shell = ChildProcessByStdio<Writable, Readable, null>;

class OutputEvent<T> {
    private readonly listeners = new Set<(value: T) => void>();

    readonly event: Event<T> = (listener, thisArgs, disposables) => {
        const callback = (value: T) => listener.call(thisArgs, value);
        this.listeners.add(callback);
        const disposable = { dispose: () => { this.listeners.delete(callback); } };
        disposables?.push(disposable);
        return disposable;
    };

    emit(value: T): void {
        for (const listener of this.listeners) {
            listener(value);
        }
    }
}

export class PromptStream {
    private remainder = "";
    private readonly primary: string;
    private readonly continuation: string;

    constructor(
        prefix: string,
        private readonly output: (text: string) => void,
        private readonly prompt: (prompt: Prompt) => void,
    ) {
        this.primary = prefix + "P";
        this.continuation = prefix + "C";
    }

    write(chunk: string): void {
        let input = this.remainder + chunk;
        while (input.length > 0) {
            const primary = input.indexOf(this.primary);
            const continuation = input.indexOf(this.continuation);
            const isPrimary = primary >= 0 && (continuation < 0 || primary < continuation);
            const index = isPrimary ? primary : continuation;
            if (index < 0) {
                break;
            }
            if (index > 0) {
                this.output(input.slice(0, index));
            }
            this.prompt(isPrimary ? "ready" : "continuation");
            input = input.slice(index + this.primary.length);
        }

        // Save only the suffix which could still be part of a prompt.
        let length = Math.min(input.length, this.primary.length - 1);
        while (length > 0) {
            const suffix = input.slice(-length);
            if (this.primary.startsWith(suffix) || this.continuation.startsWith(suffix)) {
                break;
            }
            length--;
        }
        this.remainder = input.slice(input.length - length);
        if (input.length > length) {
            this.output(input.slice(0, input.length - length));
        }
    }

    end(): void {
        if (this.remainder) {
            this.output(this.remainder);
            this.remainder = "";
        }
    }
}

const quoteRcWord = (text: string): string => "'" + text.replaceAll("'", "''") + "'";
const safeDisplay = (text: string): string => text.replace(
    /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g,
    (character) => "\\x" + character.charCodeAt(0).toString(16).padStart(2, "0"),
);
const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });

export class ManagedConsole implements Pseudoterminal {
    private readonly output = new OutputEvent<string>();
    private readonly exited = new OutputEvent<number | undefined>();
    private readonly changed = new OutputEvent<void>();
    readonly onDidWrite = this.output.event;
    // Leaving onDidClose unset keeps the transcript available after the shell exits.
    readonly onDidExit = this.exited.event;

    private child?: Shell;
    private shutdownTimer?: NodeJS.Timeout;
    private state: State = "starting";
    private revision = 0;
    private pendingEditorSend = false;
    private draft = "";
    private history: string[] = [];
    private historyIndex = 0;
    private historyDraft = "";
    private columns = 80;
    private inputFragment = "";
    private paste = false;
    private previousCR = false;
    private outputLineOpen = false;
    private lineDrawn = false;
    private readonly marker = "__rcrs_" + randomBytes(16).toString("hex") + "__";
    private readonly stream = new PromptStream(
        this.marker,
        (text) => this.shellOutput(text),
        (role) => this.shellPrompt(role),
    );

    constructor(private readonly options: ConsoleOptions) {}

    get ready(): boolean {
        return this.state === "ready" && this.draft.length === 0 && !this.paste;
    }

    get closed(): boolean {
        return this.state === "closed";
    }

    get generation(): number {
        return this.revision;
    }

    open(initialDimensions?: TerminalDimensions): void {
        if (this.child || this.closed) {
            return;
        }
        if (initialDimensions) {
            this.columns = initialDimensions.columns;
        }
        const { executable, args, cwd, startupFile } = this.options;

        // The fixed wrapper merges the streams before prompt detection. The executable
        // and all argument values are passed verbatim as positional parameters.
        try {
            const child = spawn("/bin/sh", ["-c", 'exec "$@" 2>&1', "rcrs-console", executable, ...args, "-p", "-i"], {
                cwd,
                detached: true,
                stdio: ["pipe", "pipe", "ignore"],
                env: {
                    ...process.env,
                    NO_COLOR: "1",
                    TERM: "dumb",
                    RCRS_HISTORY_PERSIST: "0",
                    RCRS_TERMINAL_INTEGRATION: "0",
                },
            });
            this.child = child;
            child.stdout.setEncoding("utf8");
            child.stdout.on("data", (text: string) => this.stream.write(text));
            child.once("error", (error) => {
                this.finish(undefined, error.message);
            });
            child.once("exit", () => {
                if (!this.closed) {
                    this.state = "eof";
                    this.bump();
                }
            });
            child.once("close", (code, signal) => {
                this.finish(code ?? undefined, signal ?? undefined);
            });
            child.stdin.on("error", (error: NodeJS.ErrnoException) => {
                if (error.code !== "EPIPE" && !this.closed) {
                    this.finish(undefined, error.message);
                }
            });

            const startup = startupFile ? "builtin . " + quoteRcWord(startupFile) + "; " : "";
            this.write("\x1b[?2004hStarting rcrs console…\n");
            const primary = quoteRcWord(this.marker + "P");
            const continuation = quoteRcWord(this.marker + "C");
            this.input("fn sigint {}; " + startup + "prompt=(" + primary + " " + continuation + ")\n");
        } catch (error) {
            this.finish(undefined, error instanceof Error ? error.message : String(error));
        }
    }

    setDimensions(dimensions: TerminalDimensions): void {
        this.columns = dimensions.columns;
        if (this.lineDrawn) {
            this.redraw();
        }
    }

    waitUntilReady(timeoutMs = 5000): Promise<void> {
        if (this.ready) {
            return Promise.resolve();
        }
        if (this.closed) {
            return Promise.reject(new Error("The rcrs console closed before reaching its prompt."));
        }
        return new Promise((resolve, reject) => {
            const listener = this.changed.event(() => {
                if (this.ready || this.closed) {
                    listener.dispose();
                    clearTimeout(timeout);
                    if (this.ready) {
                        resolve();
                    } else {
                        reject(new Error("The rcrs console closed before reaching its prompt."));
                    }
                }
            });
            const timeout = setTimeout(() => {
                listener.dispose();
                reject(new Error("The rcrs console did not reach its prompt. Use rcrs: Restart Console."));
            }, timeoutMs);
        });
    }

    send(source: string): void {
        if (!this.ready) {
            throw new Error("The rcrs console is not ready. Wait for its primary prompt and clear any manual input.");
        }
        if (source.includes("\0")) {
            throw new Error("rcrs source cannot contain a NUL byte.");
        }
        this.clearLine();
        this.write("rcrs> " + safeDisplay(source).replace(/\r\n/g, "\n") + (source.endsWith("\n") ? "" : "\n"));
        this.remember(source);
        this.pendingEditorSend = true;
        this.state = "busy";
        this.input("builtin eval " + quoteRcWord(source) + "\n");
        this.bump();
    }

    handleInput(data: string): void {
        if (this.closed || this.state === "starting" || this.state === "eof") {
            return;
        }
        let input = this.inputFragment + data;
        const previousDraft = this.draft;
        this.inputFragment = "";
        while (input.length > 0 && !this.closed) {
            if (input.startsWith("\x1b")) {
                const escape = /^\x1b(?:\[[0-?]*[ -/]*[@-~]|O[@-~]|[^\[O])/.exec(input);
                if (!escape) {
                    this.inputFragment = input.length < 64 ? input : "";
                    break;
                }
                input = input.slice(escape[0].length);
                this.escape(escape[0]);
                continue;
            }
            const character = String.fromCodePoint(input.codePointAt(0)!);
            input = input.slice(character.length);
            if (character === "\n" && this.previousCR) {
                this.previousCR = false;
                continue;
            }
            this.previousCR = character === "\r";
            if (this.paste) {
                if (character === "\r" || character === "\n") {
                    this.draft += "\n";
                } else if (character === "\t" || character >= " ") {
                    this.draft += character;
                }
            } else {
                this.key(character);
            }
        }
        if (this.draft !== previousDraft && (this.lineDrawn || this.draft)) {
            this.redraw();
        }
        this.bump();
    }

    close(): void {
        if (this.closed) {
            return;
        }
        if (!this.child) {
            this.finish();
            return;
        }
        this.state = "eof";
        this.input("", true);
        this.signal("SIGTERM");
        this.shutdownTimer ??= setTimeout(() => this.signal("SIGKILL"), 500);
        this.shutdownTimer.unref();
        this.bump();
    }

    private input(text: string, end = false): void {
        const stdin = this.child?.stdin;
        if (stdin && !stdin.destroyed && !stdin.writableEnded) {
            if (end) {
                stdin.end(text);
            } else {
                stdin.write(text);
            }
        }
    }

    private signal(signal: NodeJS.Signals): void {
        if (!this.child?.pid) {
            return;
        }
        try {
            // The negative PID addresses only this console's detached POSIX group.
            process.kill(-this.child.pid, signal);
        } catch (error) {
            if ((error as NodeJS.ErrnoException).code !== "ESRCH") {
                this.write("\n" + safeDisplay(String(error)) + "\n");
            }
        }
    }

    private finish(code?: number, detail?: string): void {
        if (this.closed) {
            return;
        }
        clearTimeout(this.shutdownTimer);
        this.stream.end();
        this.child = undefined;
        this.state = "closed";
        this.clearLine();
        this.newline();
        this.write("\x1b[?2004lrcrs console closed" + (detail ? " (" + safeDisplay(detail) + ")" : "") +
            (code === undefined ? "" : " with exit code " + code) +
            ". Use rcrs: Restart Console.\n");
        this.bump();
        this.exited.emit(code);
    }

    private shellOutput(text: string): void {
        const showDraft = this.lineDrawn;
        this.clearLine();
        this.write(text);
        if (showDraft) {
            this.redraw();
        }
    }

    private shellPrompt(role: Prompt): void {
        if (this.state === "eof" || this.closed) {
            return;
        }
        if (role === "continuation" && this.pendingEditorSend) {
            return;
        }
        this.pendingEditorSend = false;
        this.state = role;
        this.redraw();
        this.changed.emit();
    }

    private key(character: string): void {
        switch (character) {
            case "\r":
            case "\n":
                this.submit();
                break;
            case "\x03":
                this.interrupt();
                break;
            case "\x04":
                if (this.draft.length === 0) {
                    this.clearLine();
                    this.write("^D\n");
                    this.state = "eof";
                    this.input("", true);
                }
                break;
            case "\x08":
            case "\x7f": {
                const tail = segmenter.segment(this.draft).containing(this.draft.length - 1);
                if (tail) {
                    this.draft = this.draft.slice(0, tail.index);
                }
                break;
            }
            case "\x15":
                this.draft = "";
                break;
            default:
                if (character === "\t" || (character >= " " && character !== "\x7f")) {
                    this.draft += character;
                }
        }
    }

    private escape(sequence: string): void {
        if (sequence === "\x1b[200~" || sequence === "\x1b[201~") {
            this.paste = sequence === "\x1b[200~";
            return;
        }
        if (this.state !== "ready") {
            return;
        }
        const up = sequence === "\x1b[A" || sequence === "\x1bOA";
        const down = sequence === "\x1b[B" || sequence === "\x1bOB";
        if (up || down) {
            if (this.historyIndex === this.history.length) {
                this.historyDraft = this.draft;
            }
            this.historyIndex = Math.max(0, Math.min(this.history.length, this.historyIndex + (up ? -1 : 1)));
            this.draft = this.history[this.historyIndex] ?? this.historyDraft;
        }
    }

    private interrupt(): void {
        this.clearLine();
        this.draft = "";
        this.write("^C\n");
        if (this.state === "ready") {
            this.redraw();
        } else if (this.state === "continuation") {
            // A pipe-backed shell cannot discard a partial parse through terminal editing.
            this.close();
        } else {
            this.signal("SIGINT");
        }
    }

    private submit(): void {
        const shellInput = this.state === "ready" || this.state === "continuation";
        const text = this.draft;
        this.clearLine();
        this.draft = "";
        this.write((shellInput ? this.displayPrompt() : "") + safeDisplay(text) + "\n");
        if (shellInput) {
            this.remember(text);
            this.state = "busy";
        }
        this.input(text + "\n");
    }

    private remember(text: string): void {
        if (text.trim() && this.history.at(-1) !== text) {
            this.history.push(text);
            if (this.history.length > 1000) {
                this.history.shift();
            }
        }
        this.historyIndex = this.history.length;
        this.historyDraft = "";
    }

    private redraw(): void {
        this.clearLine();
        this.newline();
        const prompt = this.displayPrompt();
        const text = safeDisplay(this.draft).replace(/[\r\n\t]/g, (character) => character === "\t" ? "⇥" : "↵");
        // Use a conservative allowance for wide glyphs to keep the draft on one row.
        const characters = [...segmenter.segment(text)].map((entry) => entry.segment);
        const available = Math.max(0, Math.floor((this.columns - prompt.length - 2) / 2));
        const clipped = characters.length > available;
        this.write(prompt + (clipped ? "…" : "") + characters.slice(characters.length - available).join(""));
        this.lineDrawn = true;
    }

    private displayPrompt(): string {
        switch (this.state) {
            case "ready": return "rcrs> ";
            case "continuation": return "rcrs...> ";
            default: return "";
        }
    }

    private clearLine(): void {
        if (this.lineDrawn) {
            this.write("\r\x1b[2K");
            this.lineDrawn = false;
            this.outputLineOpen = false;
        }
    }

    private newline(): void {
        if (this.outputLineOpen) {
            this.write("\n");
        }
    }

    private write(text: string): void {
        if (text) {
            this.outputLineOpen = !text.endsWith("\n");
            this.output.emit(text.replace(/(?<!\r)\n/g, "\r\n"));
        }
    }

    private bump(): void {
        this.revision++;
        this.changed.emit();
    }
}
