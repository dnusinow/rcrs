const assert = require("node:assert/strict");
const path = require("node:path");
const { test } = require("node:test");
const { SourceSnapshot, analyze } = require("../out/analysis.js");

const profile = {
    executable: process.env.RCRS_TEST_PROGRAM || path.resolve(__dirname, "../../../target/debug/rcrs"),
    cwd: __dirname,
    args: ["--dialect=plan9port", "--structured-data"],
};

test("byte ranges from the analyzer map back to CRLF and emoji editor text", async () => {
    const raw = "echo hi\r\necho '😀' )\r\n";
    const snapshot = new SourceSnapshot(raw);
    const result = await analyze(profile, snapshot.text, new AbortController().signal);
    const { start, end } = result.diagnostics[0].range;
    assert.equal(raw.slice(snapshot.editorOffset(start), snapshot.editorOffset(end)), ")");
});

test("a function send selects the innermost unsaved function", async () => {
    const raw = "echo '😀'\r\nfn outer {\r\n fn inner { echo hi }\r\n}\r\n";
    const snapshot = new SourceSnapshot(raw);
    const result = await analyze(profile, snapshot.text, new AbortController().signal);
    const extent = snapshot.functionAt(result, raw.indexOf("echo hi"));
    assert.equal(raw.slice(extent.start, extent.end), "fn inner { echo hi }");
});
