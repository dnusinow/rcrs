'use strict';

const assert = require('node:assert/strict');
const { mkdtempSync, rmSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const test = require('node:test');
const { ManagedConsole, PromptStream } = require('../out/console.js');

test('prompt tracking handles split markers and emits intervening output', () => {
  const events = [];
  const parser = new PromptStream('private-', (text) => events.push(text), (role) => events.push(role));
  parser.write('plain output pri');
  parser.write('vate-Cmore output private');
  parser.write('-Ptail priv');
  parser.end();
  assert.deepEqual(events, ['plain output ', 'continuation', 'more output ', 'ready', 'tail ', 'priv']);
});

const executable = process.env.RCRS_TEST_PROGRAM;
const args = ['--dialect=plan9port', '--structured-data'];

test('the managed console keeps shell state and rejects editor sends while stdin is busy',
  { skip: !executable, timeout: 7500 }, async () => {
    const cwd = mkdtempSync(join(tmpdir(), 'rcrs-vscode-console-'));
    const console = new ManagedConsole({ executable, args, cwd });
    let output = '';
    console.onDidWrite((text) => { output += text; });
    try {
      console.open();
      await console.waitUntilReady();
      console.send("item='it''s working'; fn example {\ncat <<'END'\nfrom a heredoc\nEND\n}");
      assert.equal(console.ready, false);
      await console.waitUntilReady();
      console.send("example; printf 'value=%s\\n' $item");
      await console.waitUntilReady();
      assert.match(output, /from a heredoc\r\nvalue=it's working\r\n/);
      assert.doesNotMatch(output, /__rcrs_\w+__/);

      console.send('head -n 1');
      assert.throws(() => console.send('echo should-not-run'), /ready/i);
      const generation = console.generation;
      console.handleInput('manual child input\r');
      await console.waitUntilReady();
      assert.ok(console.generation > generation);
      assert.match(output, /manual child input\r\nmanual child input\r\n/);

      console.handleInput('\x1b[200~echo high\necho low\x1b[201~');
      assert.equal(console.ready, false);
      assert.doesNotMatch(output, /high\r\nlow\r\n/);
      console.handleInput('\x03');
      assert.equal(console.ready, true);
      console.send('sleep 60');
      await delay(100);
      console.handleInput('\x03');
      await console.waitUntilReady();
      assert.equal(console.closed, false);
    } finally {
      console.close();
      rmSync(cwd, { recursive: true, force: true });
    }
  });

test('startup files and cwd belong to each managed session, and EOF preserves the transcript',
  { skip: !executable, timeout: 7500 }, async () => {
    const { writeFileSync, mkdirSync, realpathSync } = require('node:fs');
    const cwd = mkdtempSync(join(tmpdir(), 'rcrs-vscode-console-'));
    const startupFile = join(cwd, "startup's file");
    writeFileSync(startupFile, "item='configured'\n");
    mkdirSync(join(cwd, 'nested'));
    const first = new ManagedConsole({ executable, args, cwd, startupFile });
    const second = new ManagedConsole({ executable, args, cwd });
    let firstOutput = '';
    let secondOutput = '';
    first.onDidWrite((text) => { firstOutput += text; });
    second.onDidWrite((text) => { secondOutput += text; });
    try {
      first.open();
      second.open();
      await Promise.all([first.waitUntilReady(), second.waitUntilReady()]);
      first.send('cd nested; pwd; echo $item');
      second.send("pwd; echo $item");
      await Promise.all([first.waitUntilReady(), second.waitUntilReady()]);
      assert.ok(firstOutput.includes(realpathSync(join(cwd, 'nested')) + '\r\nconfigured\r\n'));
      assert.ok(secondOutput.includes(realpathSync(cwd) + '\r\n'));
      assert.doesNotMatch(secondOutput, /configured/);
      const exited = new Promise((resolve) => first.onDidExit(resolve));
      first.handleInput('\x04');
      assert.equal(await exited, 0);
      assert.equal(first.closed, true);
      assert.match(firstOutput, /rcrs console closed/);
      assert.equal(second.ready, true);
    } finally {
      first.close();
      second.close();
      rmSync(cwd, { recursive: true, force: true });
    }
  });
