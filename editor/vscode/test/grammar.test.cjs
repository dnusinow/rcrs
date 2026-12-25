const assert = require("node:assert/strict");
const fs = require("node:fs");
const { join } = require("node:path");
const { before, test } = require("node:test");
const { createOnigScanner, createOnigString, loadWASM } = require("vscode-oniguruma");
const { INITIAL, Registry, parseRawGrammar } = require("vscode-textmate");

let grammar;

before(async () => {
  await loadWASM(fs.readFileSync(require.resolve("vscode-oniguruma/release/onig.wasm")));
  const path = join(__dirname, "../syntaxes/rcrs.tmLanguage.json");
  const registry = new Registry({
    onigLib: Promise.resolve({ createOnigScanner, createOnigString }),
    loadGrammar: async (name) =>
      name === "source.rcrs" ? parseRawGrammar(fs.readFileSync(path, "utf8"), path) : null,
  });
  grammar = await registry.loadGrammar("source.rcrs");
});

function tokenize(lines, ruleStack = INITIAL) {
  return lines.map((line) => {
    const result = grammar.tokenizeLine(line, ruleStack);
    ruleStack = result.ruleStack;
    return { line, ...result };
  });
}

function hasScope(result, text, scope) {
  const position = result.line.indexOf(text);
  assert.notEqual(position, -1, `could not find ${text} in ${result.line}`);
  const token = result.tokens.find(({ startIndex, endIndex }) =>
    startIndex <= position && position < endIndex);
  return token?.scopes.includes(scope) ?? false;
}

test("highlights native operators, names, and structural punctuation", () => {
  const lines = tokenize([
    "fn greet 'second name' {",
    "  config={{message (hello world)}}",
    "  map lam{ to rcrs $___private } *{ $list } **{ echo hello } ***{ nope } |> to json | cat",
    "}",
  ]);
  assert.ok(hasScope(lines[0], "fn", "storage.type.function.rcrs"));
  assert.ok(hasScope(lines[0], "greet", "entity.name.function.rcrs"));
  assert.ok(hasScope(lines[0], "second name", "entity.name.function.rcrs"));
  assert.ok(hasScope(lines[1], "config", "variable.other.assignment.rcrs"));
  assert.ok(hasScope(lines[1], "{{", "punctuation.section.dictionary.rcrs"));
  assert.ok(hasScope(lines[1], "(", "punctuation.section.parens.rcrs"));
  assert.ok(hasScope(lines[2], "lam", "storage.type.function.rcrs"));
  assert.ok(hasScope(lines[2], "*{", "keyword.operator.expansion.rcrs"));
  assert.ok(hasScope(lines[2], "**{", "keyword.operator.expansion.rcrs"));
  assert.ok(!hasScope(lines[2], "***{", "keyword.operator.expansion.rcrs"));
  assert.ok(hasScope(lines[2], "private", "variable.other.rcrs"));
  assert.ok(hasScope(lines[2], "|>", "keyword.operator.pipe.data.rcrs"));
  assert.ok(hasScope(lines[2], "| cat", "keyword.operator.pipe.byte.rcrs"));
});

test("honors rc quote escaping, comments at token boundaries and variable operators", () => {
  const lines = tokenize([
    "#!/usr/bin/env rcrs",
    "echo 'it''s # literal' foo#bar # comment",
    "echo $#items $\"items $^items $__hidden $_flat",
  ]);
  assert.ok(hasScope(lines[0], "#!", "meta.shebang.rcrs"));
  assert.ok(hasScope(lines[1], "''", "constant.character.escape.apostrophe.rcrs"));
  assert.ok(hasScope(lines[1], "# literal", "string.quoted.single.rcrs"));
  assert.ok(!hasScope(lines[1], "#bar", "comment.line.number-sign.rcrs"));
  assert.ok(hasScope(lines[1], "# comment", "comment.line.number-sign.rcrs"));
  for (const operator of ["#items", '"items', "^items"]) {
    assert.ok(hasScope(lines[2], operator, "keyword.operator.expansion.rcrs"));
  }
  assert.ok(hasScope(lines[2], "__hidden", "variable.other.rcrs"));
  assert.ok(hasScope(lines[2], "_flat", "variable.other.rcrs"));
});

test("tracks quoted and unquoted heredocs and resumes after exact terminators", () => {
  const lines = tokenize([
    "cat <<[0]END | cat # header",
    "$expanded $$escaped",
    "END extra",
    "END",
    "cat <<'it''s literal'",
    "$literal # still text",
    "it's literal",
    "fn after { echo ok }",
  ]);
  assert.ok(hasScope(lines[0], "<<[0]", "keyword.operator.heredoc.rcrs"));
  assert.ok(hasScope(lines[0], "# header", "comment.line.number-sign.rcrs"));
  assert.ok(hasScope(lines[1], "expanded", "variable.other.rcrs"));
  assert.ok(hasScope(lines[1], "$$escaped", "constant.character.escape.dollar.rcrs"));
  assert.ok(hasScope(lines[2], "END extra", "string.unquoted.heredoc.rcrs"));
  assert.ok(hasScope(lines[3], "END", "entity.name.tag.heredoc.rcrs"));
  assert.ok(hasScope(lines[5], "$literal", "string.quoted.heredoc.rcrs"));
  assert.ok(!hasScope(lines[5], "literal", "variable.other.rcrs"));
  assert.ok(hasScope(lines[7], "after", "entity.name.function.rcrs"));
});

test("incremental tokenization recovers after closing a quote or heredoc", () => {
  const opening = tokenize(["echo 'one"])[0];
  const oldQuote = tokenize(["next line", "fn hidden { }"], opening.ruleStack);
  assert.ok(hasScope(oldQuote[1], "hidden", "string.quoted.single.rcrs"));
  const fixedQuote = tokenize(["next line'", "fn shown { }"], opening.ruleStack);
  assert.ok(hasScope(fixedQuote[1], "shown", "entity.name.function.rcrs"));

  const heredoc = tokenize(["cat <<EOF", "body"])[1];
  const oldHeredoc = tokenize(["TYPO", "fn hidden { }"], heredoc.ruleStack);
  assert.ok(hasScope(oldHeredoc[1], "hidden", "string.unquoted.heredoc.rcrs"));
  const fixedHeredoc = tokenize(["EOF", "fn shown { }"], heredoc.ruleStack);
  assert.ok(hasScope(fixedHeredoc[1], "shown", "entity.name.function.rcrs"));
});
