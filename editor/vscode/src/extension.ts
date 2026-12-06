import * as vscode from "vscode";
import { dirname, isAbsolute, resolve } from "node:path";
import { homedir } from "node:os";
import {
    CloseAction,
    ErrorAction,
    InitializeParams,
    LanguageClient,
    LanguageClientOptions,
    RevealOutputChannelOn,
} from "vscode-languageclient/node";
import { analyze, Profile, Finding, SourceSnapshot } from "./analysis";
import { ManagedConsole } from "./console";

interface Scope {
    key: string;
    directory: string;
    label: string;
    folder?: vscode.WorkspaceFolder;
    uri: vscode.Uri;
}

function scopeFor(uri: vscode.Uri): Scope {
    const folder = vscode.workspace.getWorkspaceFolder(uri);
    const directory = folder?.uri.fsPath ?? dirname(uri.fsPath);
    return {
        key: folder?.uri.toString() ?? `loose:${directory}`,
        directory,
        label: folder?.name ?? directory,
        folder,
        uri,
    };
}

function settings(scope: Scope) {
    const config = vscode.workspace.getConfiguration("rcrs", scope.uri);
    const executable = config.get("executablePath", "rcrs");
    const fromScope = (path: string) => resolve(scope.directory, path.replace(/^~\//, `${homedir()}/`));
    const dialect = config.get<"plan9port" | "rakitzis">("dialect", "plan9port");
    const rcCompat = config.get("rcCompat", false);
    const startupFile = config.get("console.startupFile", "");
    const profile: Profile = {
        executable: executable.includes("/") || isAbsolute(executable) ? fromScope(executable) : executable,
        args: [`--dialect=${dialect}`, rcCompat ? "--rc-compat" : "--structured-data"],
        cwd: scope.directory,
        startupFile: startupFile ? fromScope(startupFile) : undefined,
    };
    const cwd = config.get("analysis.cwd", "");
    return {
        profile,
        initializationOptions: {
            dialect,
            rc_compat: rcCompat,
            cwd: cwd ? fromScope(cwd) : scope.directory,
            path: config.get<string[]>("analysis.path", []).map(fromScope),
        },
    };
}

function processSupport(): boolean {
    return vscode.workspace.isTrusted && !vscode.env.remoteName &&
        (process.platform === "darwin" || process.platform === "linux");
}

function requireProcessSupport(): void {
    if (!vscode.workspace.isTrusted) throw new Error("Trust this workspace to use rcrs process features.");
    if (!processSupport()) throw new Error("rcrs processes currently require local desktop VS Code on macOS or Linux.");
}

class RcrsClient extends LanguageClient {
    protected override fillInitializeParams(params: InitializeParams): void {
        super.fillInitializeParams(params);
        const folder = this.clientOptions.workspaceFolder;
        params.rootUri = folder?.uri.toString() ?? null;
        params.rootPath = folder?.uri.fsPath ?? null;
        params.workspaceFolders = folder ? [{ name: folder.name, uri: folder.uri.toString() }] : [];
    }
}

interface Server {
    client: RcrsClient;
    fingerprint: string;
}

interface ConsoleSession {
    scope: Scope;
    name: string;
    profile: Profile;
    console: ManagedConsole;
    terminal: vscode.Terminal;
}

class Extension {
    private readonly output = vscode.window.createOutputChannel("rcrs Language Server");
    private readonly diagnostics = vscode.languages.createDiagnosticCollection("rcrs-send");
    private readonly servers = new Map<string, Server>();
    private readonly sessions = new Set<ConsoleSession>();
    private readonly selected = new Map<string, ConsoleSession>();
    private readonly checks = new Map<ConsoleSession, { document: vscode.TextDocument; abort: AbortController }>();
    private readonly subscriptions: vscode.Disposable[] = [];
    private refreshWork: Promise<void> = Promise.resolve();
    private closed = false;

    constructor() {
        this.command("restartLanguageServer", async () => {
            requireProcessSupport();
            await this.refresh(true);
        });
        this.command("startConsole", async () => {
            const scope = await this.activeScope();
            if (scope) this.destination(scope).terminal.show();
        });
        this.command("newConsole", async () => {
            const scope = await this.activeScope();
            if (!scope) return;
            const name = await vscode.window.showInputBox({ prompt: "Name the rcrs console", validateInput: value => {
                const name = value.trim();
                if (!name) return "Enter a console name.";
                if (this.liveConsoles(scope).some(session => session.name === name)) return "A console already has that name.";
                return undefined;
            } });
            if (name?.trim()) this.createConsole(scope, name.trim()).terminal.show();
        });
        this.command("selectConsole", async () => {
            const scope = await this.activeScope();
            if (!scope) return;
            const sessions = this.liveConsoles(scope);
            const choice = await vscode.window.showQuickPick(sessions.map(session => ({
                label: session.name, description: scope.label, session,
            })), { placeHolder: "Select a console for this workspace folder" });
            if (choice) {
                this.select(scope, choice.session);
                choice.session.terminal.show();
            }
        });
        this.command("restartConsole", async () => {
            const scope = await this.activeScope();
            if (!scope) return;
            const previous = this.selected.get(scope.key);
            if (previous && !previous.console.closed) {
                const choice = await vscode.window.showWarningMessage(
                    `Restart rcrs: ${previous.name}? Shell variables and functions will be lost.`,
                    { modal: true }, "Restart");
                if (choice !== "Restart") return;
                this.checks.get(previous)?.abort.abort();
                previous.console.close();
            }
            this.createConsole(scope, previous?.name ?? "default").terminal.show();
        });
        this.command("openTerminal", async () => {
            const scope = await this.activeScope();
            if (!scope) return;
            const profile = settings(scope).profile;
            vscode.window.createTerminal({
                name: `rcrs Terminal • ${scope.label}`,
                shellPath: profile.executable,
                shellArgs: [...profile.args, "-i"],
                cwd: profile.cwd,
                isTransient: true,
            }).show();
        });
        this.command("sendSelection", () => this.send("selection"));
        this.command("sendFunction", () => this.send("function"));
        this.command("sendFile", () => this.send("file"));

        this.subscriptions.push(
            vscode.workspace.onDidOpenTextDocument(document => {
                if (document.languageId === "rcrs") void this.refresh();
            }),
            vscode.workspace.onDidCloseTextDocument(document => {
                this.cancel(document);
                if (document.languageId === "rcrs") void this.refresh();
            }),
            vscode.workspace.onDidChangeTextDocument(event => this.cancel(event.document)),
            vscode.workspace.onDidChangeWorkspaceFolders(() => void this.refresh()),
            vscode.workspace.onDidGrantWorkspaceTrust(() => void this.refresh()),
            vscode.workspace.onDidChangeConfiguration(event => {
                if (!event.affectsConfiguration("rcrs")) return;
                void this.refresh();
                for (const session of this.sessions) {
                    if (session.console.closed) continue;
                    if (JSON.stringify(session.profile) !== JSON.stringify(settings(session.scope).profile)) {
                        this.checks.get(session)?.abort.abort();
                        this.output.appendLine(`Console ${session.name} needs a restart to use its updated settings.`);
                    }
                }
            }),
            vscode.window.onDidCloseTerminal(terminal => {
                const session = [...this.sessions].find(item => item.terminal === terminal);
                if (!session) return;
                this.checks.get(session)?.abort.abort();
                session.console.close();
                this.sessions.delete(session);
                if (this.selected.get(session.scope.key) === session) this.selected.delete(session.scope.key);
            }),
        );
        void this.refresh();
    }

    private command(id: string, run: () => Promise<void>): void {
        this.subscriptions.push(vscode.commands.registerCommand(`rcrs.${id}`, async () => {
            try {
                requireProcessSupport();
                await run();
            } catch (error) {
                void vscode.window.showErrorMessage(`rcrs: ${error instanceof Error ? error.message : String(error)}`);
            }
        }));
    }

    private async activeScope(): Promise<Scope | undefined> {
        const uri = vscode.window.activeTextEditor?.document.uri;
        if (uri?.scheme === "file") return scopeFor(uri);
        const folders = (vscode.workspace.workspaceFolders ?? []).filter(folder => folder.uri.scheme === "file");
        if (folders.length === 1) return scopeFor(folders[0].uri);
        if (folders.length > 1) {
            const choice = await vscode.window.showQuickPick(folders.map(folder => ({
                label: folder.name, description: folder.uri.fsPath, folder,
            })));
            return choice && scopeFor(choice.folder.uri);
        }
        throw new Error("Open an rcrs file or a workspace folder first.");
    }

    private refresh(force = false): Promise<void> {
        this.refreshWork = this.refreshWork.then(() => this.refreshServers(force)).catch(error => {
            this.output.appendLine(String(error));
        });
        return this.refreshWork;
    }

    private async refreshServers(force: boolean): Promise<void> {
        const wanted = new Map<string, Scope>();
        if (!this.closed && processSupport()) {
            for (const document of vscode.workspace.textDocuments) {
                if (document.languageId !== "rcrs" || document.uri.scheme !== "file") continue;
                const scope = scopeFor(document.uri);
                wanted.set(scope.key, scope);
            }
        }
        for (const [key, server] of this.servers) {
            const scope = wanted.get(key);
            if (!force && scope && server.fingerprint === JSON.stringify(settings(scope))) continue;
            this.servers.delete(key);
            await server.client.dispose();
        }
        if (this.closed) return;
        await Promise.all([...wanted.values()].filter(scope => !this.servers.has(scope.key)).map(scope => this.startServer(scope)));
    }

    private async startServer(scope: Scope): Promise<void> {
        const configuration = settings(scope);
        const { profile, initializationOptions } = configuration;
        const belongs = (uri: vscode.Uri) => uri.scheme === "file" && scopeFor(uri).key === scope.key;
        const options: LanguageClientOptions = {
            documentSelector: [{ language: "rcrs", scheme: "file" }],
            workspaceFolder: scope.folder,
            initializationOptions,
            outputChannel: this.output,
            revealOutputChannelOn: RevealOutputChannelOn.Never,
            initializationFailedHandler: () => false,
            errorHandler: {
                error: () => ({ action: ErrorAction.Shutdown }),
                closed: () => ({ action: CloseAction.DoNotRestart }),
            },
            middleware: {
                didOpen: async (document, next) => { if (belongs(document.uri)) await next(document); },
                didChange: async (event, next) => { if (belongs(event.document.uri)) await next(event); },
                didClose: async (document, next) => { if (belongs(document.uri)) await next(document); },
                handleDiagnostics: (uri, diagnostics, next) => { if (belongs(uri)) next(uri, diagnostics); },
                provideHover: (document, position, token, next) => belongs(document.uri)
                    ? next(document, position, token) : undefined,
                provideDefinition: (document, position, token, next) => belongs(document.uri)
                    ? next(document, position, token) : undefined,
                provideDocumentSymbols: (document, token, next) => belongs(document.uri)
                    ? next(document, token) : undefined,
                provideCompletionItem: (document, position, context, token, next) => belongs(document.uri)
                    ? next(document, position, context, token) : undefined,
            },
        };
        const client = new RcrsClient(`rcrs:${scope.key}`, `rcrs • ${scope.label}`, {
            command: profile.executable, args: [...profile.args, "--lsp"], options: { cwd: profile.cwd },
        }, options);
        this.servers.set(scope.key, { client, fingerprint: JSON.stringify(configuration) });
        try {
            await client.start();
            if (client.initializeResult?.capabilities.experimental?.rcrsHelp !== 1) {
                await client.stop();
                throw new Error("This rcrs executable does not expose the required language server capabilities.");
            }
        } catch (error) {
            this.output.appendLine(`${scope.label}: ${String(error)}`);
            void vscode.window.showWarningMessage(
                `rcrs could not start for ${scope.label}. Check rcrs.executablePath and use a current rcrs binary.`,
                "Show Log", "Open Settings",
            ).then(choice => {
                if (choice === "Show Log") this.output.show();
                if (choice === "Open Settings") void vscode.commands.executeCommand("workbench.action.openSettings", "rcrs.executablePath");
            });
        }
    }

    private liveConsoles(scope: Scope): ConsoleSession[] {
        return [...this.sessions].filter(item => item.scope.key === scope.key && !item.console.closed);
    }

    private select(scope: Scope, session: ConsoleSession): void {
        const previous = this.selected.get(scope.key);
        if (previous && previous !== session) this.checks.get(previous)?.abort.abort();
        this.selected.set(scope.key, session);
    }

    private destination(scope: Scope): ConsoleSession {
        const selected = this.selected.get(scope.key);
        if (selected && !selected.console.closed) return selected;
        const name = selected?.name ?? "default";
        return this.liveConsoles(scope).find(session => session.name === name) ?? this.createConsole(scope, name);
    }

    private createConsole(scope: Scope, name: string): ConsoleSession {
        requireProcessSupport();
        const profile = settings(scope).profile;
        const console = new ManagedConsole(profile);
        const terminal = vscode.window.createTerminal({
            name: `rcrs Console • ${scope.label} • ${name}`, pty: console, isTransient: true,
        });
        const session = { scope, name, profile, console, terminal };
        this.sessions.add(session);
        console.onDidExit(() => this.checks.get(session)?.abort.abort());
        this.select(scope, session);
        return session;
    }

    private cancel(document: vscode.TextDocument): void {
        if (document.languageId === "rcrs") this.diagnostics.delete(document.uri);
        for (const check of this.checks.values()) {
            if (check.document === document) check.abort.abort();
        }
    }

    private reportFinding(document: vscode.TextDocument, base: number, snapshot: SourceSnapshot, finding: Finding): void {
        const range = new vscode.Range(
            document.positionAt(base + snapshot.editorOffset(finding.range.start)),
            document.positionAt(base + snapshot.editorOffset(finding.range.end)),
        );
        const diagnostic = new vscode.Diagnostic(range, finding.message, vscode.DiagnosticSeverity.Error);
        diagnostic.code = finding.code;
        diagnostic.source = "rcrs send";
        this.diagnostics.set(document.uri, [diagnostic]);
        const editor = vscode.window.activeTextEditor;
        if (editor?.document === document) editor.revealRange(range);
        void vscode.window.showWarningMessage(`rcrs source was not sent. ${finding.message}`);
    }

    private async send(kind: "selection" | "function" | "file"): Promise<void> {
        const editor = vscode.window.activeTextEditor;
        if (!editor || editor.document.languageId !== "rcrs" || editor.document.uri.scheme !== "file") {
            throw new Error("Open a local rcrs editor first.");
        }
        if (kind === "selection" && (editor.selections.length !== 1 || editor.selection.isEmpty)) {
            throw new Error("Select one nonempty source region.");
        }
        const document = editor.document;
        const scope = scopeFor(document.uri);
        const session = this.selected.get(scope.key);
        if (!session || session.console.closed) throw new Error("Start a console with rcrs: Start Console first.");
        if (this.checks.has(session) || !session.console.ready) {
            throw new Error(`Wait for the ${session.name} console's next primary prompt. Restart it if its prompt changed.`);
        }
        const profile = settings(scope).profile;
        if (JSON.stringify(session.profile) !== JSON.stringify(profile)) {
            throw new Error("Console settings changed. Run rcrs: Restart Console first.");
        }

        const version = document.version;
        const generation = session.console.generation;
        const abort = new AbortController();
        this.checks.set(session, { document, abort });
        this.diagnostics.delete(document.uri);
        let base = kind === "selection" ? document.offsetAt(editor.selection.start) : 0;
        let source = kind === "selection" ? document.getText(editor.selection) : document.getText();
        let snapshot = new SourceSnapshot(source);
        try {
            if (kind === "function") {
                const cursor = document.offsetAt(editor.selection.active);
                const indexed = await analyze(profile, snapshot.text, abort.signal);
                const extent = snapshot.functionAt(indexed, cursor);
                if (!extent) throw new Error("Put the cursor in a complete named function.");
                base = extent.start;
                source = source.slice(extent.start, extent.end);
                snapshot = new SourceSnapshot(source);
            }
            if (!source.trim()) throw new Error("There is no rcrs source to send.");
            const result = await analyze(profile, snapshot.text, abort.signal);
            if (abort.signal.aborted || document.isClosed || document.version !== version ||
                this.selected.get(scope.key) !== session || session.console.generation !== generation ||
                !session.console.ready || !processSupport()) {
                throw new Error("The source or console changed during analysis. Send again to retry.");
            }
            if (result.diagnostics[0]) {
                this.reportFinding(document, base, snapshot, result.diagnostics[0]);
                return;
            }
            session.console.send(snapshot.text);
            session.terminal.show(true);
            vscode.window.setStatusBarMessage(`Sent rcrs source to ${scope.label} / ${session.name}`, 2500);
        } catch (error) {
            if (abort.signal.aborted) {
                if (!this.closed) vscode.window.setStatusBarMessage("rcrs send canceled because the source or console changed.", 3500);
                return;
            }
            throw error;
        } finally {
            this.checks.delete(session);
        }
    }

    async dispose(): Promise<void> {
        this.closed = true;
        this.subscriptions.forEach(item => item.dispose());
        for (const check of this.checks.values()) check.abort.abort();
        for (const session of this.sessions) session.console.close();
        await this.refresh();
        this.diagnostics.dispose();
        this.output.dispose();
    }
}

let current: Extension | undefined;

export function activate(): void {
    current = new Extension();
}

export async function deactivate(): Promise<void> {
    await current?.dispose();
}
