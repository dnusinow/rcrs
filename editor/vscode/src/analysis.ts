import { spawn } from "node:child_process";

export interface Profile {
    executable: string;
    args: string[];
    cwd: string;
    startupFile?: string;
}

interface ByteRange {
    start: number;
    end: number;
}

export interface Finding {
    code: string;
    message: string;
    range: ByteRange;
}

interface Symbol {
    kind: string;
    extent?: ByteRange;
}

export interface Analysis {
    diagnostics: Finding[];
    symbols: Symbol[];
}

/** A snapshot sent as UTF-8 with Unix line endings. Editor offsets use UTF-16. */
export class SourceSnapshot {
    readonly text: string;
    private readonly carriageReturns: number[] = [];

    constructor(raw: string) {
        this.text = raw.replaceAll(/\r\n/g, (_match, index: number) => {
            this.carriageReturns.push(index);
            return "\n";
        });
    }

    editorOffset(byte: number): number {
        const bytes = Buffer.from(this.text);
        let end = Math.max(0, Math.min(bytes.length, byte));
        while (end > 0 && end < bytes.length && (bytes[end] & 0xc0) === 0x80) {
            end--;
        }
        let index = bytes.toString("utf8", 0, end).length;
        for (const carriageReturn of this.carriageReturns) {
            // A position on the normalized newline maps to the original CR.
            if (carriageReturn >= index) break;
            index++;
        }
        return index;
    }

    functionAt(analysis: Analysis, offset: number): { start: number; end: number } | undefined {
        const ranges = analysis.symbols.filter(symbol => symbol.kind === "function");
        if (ranges.length && ranges.every(symbol => !symbol.extent)) {
            throw new Error("This rcrs executable lacks function ranges. Update rcrs to use Send Function.");
        }
        const removed = this.carriageReturns.filter(index => index < offset).length;
        const cursor = Buffer.byteLength(this.text.slice(0, offset - removed));
        let smallest: ByteRange | undefined;
        for (const { extent } of ranges) {
            if (extent && cursor >= extent.start && cursor <= extent.end &&
                (!smallest || extent.end - extent.start < smallest.end - smallest.start)) {
                smallest = extent;
            }
        }
        return smallest && { start: this.editorOffset(smallest.start), end: this.editorOffset(smallest.end) };
    }
}

export async function analyze(profile: Profile, source: string, signal: AbortSignal): Promise<Analysis> {
    if (source.includes("\0")) throw new Error("rcrs source contains a NUL byte.");
    return new Promise((resolve, reject) => {
        const child = spawn(profile.executable, [...profile.args, "--analyze", "-"], {
            cwd: profile.cwd,
            signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
            stdio: ["pipe", "pipe", "pipe"],
        });
        const output: Buffer[] = [];
        let size = 0;
        let stderr = "";
        child.stdout.on("data", (chunk: Buffer) => {
            size += chunk.length;
            if (size > 8 * 1024 * 1024) {
                child.kill();
                reject(new Error("rcrs analysis exceeded its output limit."));
            } else {
                output.push(chunk);
            }
        });
        child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
            stderr = (stderr + chunk).slice(-4096);
        });
        child.on("error", reject);
        child.stdin.on("error", error => {
            // If the shell rejects the request before reading stdin, report stderr.
            if ((error as NodeJS.ErrnoException).code !== "EPIPE") reject(error);
        });
        child.on("close", status => {
            if (status !== 0 && status !== 1) {
                reject(new Error(stderr.trim() || "rcrs analysis exited unexpectedly."));
                return;
            }
            try {
                const result = JSON.parse(Buffer.concat(output).toString("utf8"));
                if (result.version !== 1 || !Array.isArray(result.diagnostics) ||
                    !Array.isArray(result.symbols) || (status === 1 && !result.diagnostics.length)) {
                    throw new Error("Unexpected rcrs analysis response. Update the rcrs executable.");
                }
                resolve(result);
            } catch (error) {
                reject(error);
            }
        });
        child.stdin.end(source, "utf8");
    });
}
