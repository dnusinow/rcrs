const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const { setTimeout: pause } = require("node:timers/promises");
const vscode = require("vscode");

async function until(test) {
    const stop = Date.now() + 8000;
    do {
        const result = await test();
        if (result) return result;
        await pause(100);
    } while (Date.now() < stop);
    throw new Error("Timed out waiting for VS Code");
}

const at = (document, needle) => document.positionAt(document.getText().indexOf(needle) + 1);
const quote = value => "'" + value.replaceAll("'", "''") + "'";

exports.run = async function () {
    const folders = vscode.workspace.workspaceFolders;
    assert.ok(folders && folders.length >= 1, "Launch with a disposable workspace folder");
    const root = folders[0].uri.fsPath;
    const uri = vscode.Uri.file(path.join(root, "rcrc"));
    const helper = path.join(root, "helpers.rcrs");
    const output = path.join(root, "sent.txt");
    await fs.writeFile(helper, "fn imported { echo ok }\n");
    await fs.writeFile(uri.fsPath,
        "fn cd { builtin cd $* }\ncd /tmp\n. ./helpers.rcrs\nimported\nbind emacs ctrl-o editor push-l\n");
    const document = await vscode.workspace.openTextDocument(uri);
    assert.equal(document.languageId, "rcrs");
    const editor = await vscode.window.showTextDocument(document);
    if (await fs.stat(path.join(root, ".restricted")).catch(() => false)) {
        assert.equal(vscode.workspace.isTrusted, false);
        await vscode.commands.executeCommand("rcrs.startConsole");
        assert.ok(!vscode.window.terminals.some(terminal => terminal.name.startsWith("rcrs Console")));
        const hover = await vscode.commands.executeCommand("vscode.executeHoverProvider", uri, at(document, "bind"));
        assert.equal(hover.length, 0);
        process.stdout.write("VS Code Restricted Mode smoke passed.\n");
        return;
    }
    const get = (command, position) => vscode.commands.executeCommand(command, uri, position);
    await until(async () => {
        const hovers = await get("vscode.executeHoverProvider", at(document, "bind"));
        return hovers?.some(hover => hover.contents.some(part => String(part.value ?? part).includes("bind MAP KEYS")));
    });
    const symbols = await vscode.commands.executeCommand("vscode.executeDocumentSymbolProvider", uri);
    assert.ok(symbols.some(symbol => symbol.name === "cd"));
    const definitions = await get("vscode.executeDefinitionProvider", at(document, "imported\n"));
    const actual = await Promise.all(definitions.map(definition => fs.realpath((definition.uri ?? definition.targetUri).fsPath)));
    assert.ok(actual.includes(await fs.realpath(helper)), JSON.stringify(actual));
    const completions = await get("vscode.executeCompletionItemProvider", document.lineAt(4).range.end);
    assert.ok(completions.items.some(item => (item.label.label ?? item.label) === "push-line"));

    const position = document.lineAt(document.lineCount - 1).range.end;
    const invalid = "echo '😀' )\n";
    await editor.edit(edit => edit.insert(position, invalid));
    const diagnostics = await until(() => {
        const entries = vscode.languages.getDiagnostics(uri);
        return entries.length && entries;
    });
    assert.equal(document.getText(diagnostics[0].range), ")");
    await editor.edit(edit => edit.delete(new vscode.Range(position, document.lineAt(document.lineCount - 1).range.end)));
    await until(() => vscode.languages.getDiagnostics(uri).length === 0);

    if (folders.length > 1) {
        const folder = folders[1].uri.fsPath;
        const pathFor = root => vscode.Uri.file(path.join(root, "mode-check.rcrs"));
        for (const location of [folder, root]) {
            await fs.writeFile(pathFor(location).fsPath, "fn test { echo ok }\nx={{key value}}\n");
            await vscode.workspace.openTextDocument(pathFor(location));
        }
        const classic = await until(() => {
            const entries = vscode.languages.getDiagnostics(pathFor(folder));
            return entries.length && entries;
        });
        assert.equal(classic.length, 1);
        const native = await until(() => vscode.commands.executeCommand(
            "vscode.executeDocumentSymbolProvider", pathFor(root),
        ));
        assert.ok(native.some(symbol => symbol.name === "x"));
        assert.equal(vscode.languages.getDiagnostics(pathFor(root)).length, 0);
    }

    const source = `fn record { printf '%s' 'hello from the editor' >${quote(output)} }\nrecord\n`;
    await editor.edit(edit => edit.replace(new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length)), source));
    await vscode.commands.executeCommand("rcrs.startConsole");
    const console = vscode.window.terminals.find(terminal => terminal.name.startsWith("rcrs Console"));
    assert.ok(console, "Managed terminal created");
    await vscode.window.showTextDocument(document);
    editor.selection = new vscode.Selection(0, 25, 0, 25);
    // A start command schedules creation of the PTY in the renderer.
    await pause(500);
    await vscode.commands.executeCommand("rcrs.sendFunction");
    await pause(300);
    editor.selection = new vscode.Selection(1, 0, 1, 6);
    await vscode.commands.executeCommand("rcrs.sendSelection");
    const text = await until(() => fs.readFile(output, "utf8").catch(() => undefined));
    assert.equal(text, "hello from the editor");
    console.dispose();
    process.stdout.write("VS Code host smoke passed: highlighting registration, LSP, and managed sends.\n");
};
