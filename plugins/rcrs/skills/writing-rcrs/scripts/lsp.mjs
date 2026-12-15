import { spawn } from 'node:child_process';
import { readFile, stat } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const positionMethods = new Map([
  ['hover', 'textDocument/hover'],
  ['definition', 'textDocument/definition'],
]);

async function* readMessages(stream) {
  let buffer = Buffer.alloc(0);
  for await (const chunk of stream) {
    buffer = Buffer.concat([buffer, chunk]);
    while (true) {
      const headerEnd = buffer.indexOf('\r\n\r\n');
      if (headerEnd < 0) break;
      const header = buffer.subarray(0, headerEnd).toString('ascii');
      const length = Number(/^Content-Length: *(\d+)\r?$/im.exec(header)?.[1]);
      if (!Number.isSafeInteger(length) || length <= 0) {
        throw new Error('Invalid language server message length');
      }
      const bodyStart = headerEnd + 4;
      const bodyEnd = bodyStart + length;
      if (buffer.length < bodyEnd) break;
      yield JSON.parse(buffer.toString('utf8', bodyStart, bodyEnd));
      buffer = buffer.subarray(bodyEnd);
    }
  }
}

async function inspect(operation, file, position) {
  const path = resolve(file);
  if (!(await stat(path)).isFile()) throw new Error('Expected a regular file');
  const text = await readFile(path, 'utf8');
  const uri = pathToFileURL(path).href;
  const rootUri = pathToFileURL(process.cwd()).href;
  const textDocument = { uri };
  const executable = process.env.RCRS_LSP_EXECUTABLE || 'rcrs';
  const server = spawn(executable, ['--lsp'], { stdio: ['pipe', 'pipe', 'inherit'] });
  let transportError;
  server.on('error', (error) => { transportError = error; });
  server.stdin.on('error', (error) => { transportError ??= error; });
  const closed = new Promise((done) => server.once('close', done));
  const messages = readMessages(server.stdout);
  let timedOut = false;
  const timeout = setTimeout(() => {
    timedOut = true;
    server.kill('SIGKILL');
  }, 10_000);

  function send(method, params, id) {
    const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
    server.stdin.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]));
  }

  async function receive(matches) {
    for (;;) {
      const { value, done } = await messages.next();
      if (done) throw transportError ?? new Error('Language server closed before replying');
      if (matches(value)) return value;
    }
  }

  async function request(id, method, params) {
    send(method, params, id);
    const reply = await receive((message) => message.id === id);
    if (reply.error) throw new Error(`${method}: ${reply.error.message}`);
    return reply.result;
  }

  try {
    await request(1, 'initialize', { processId: process.pid, rootUri, capabilities: {} });
    send('initialized', {});
    send('textDocument/didOpen', {
      textDocument: { uri, text, languageId: 'rcrs', version: 1 },
    });
    const { params } = await receive((message) =>
      message.method === 'textDocument/publishDiagnostics' && message.params.uri === uri);
    const result = operation === 'diagnostics'
      ? params.diagnostics
      : await request(2, positionMethods.get(operation), { textDocument, position });
    await request(3, 'shutdown', null);
    send('exit');
    server.stdin.end();
    if (await closed !== 0) throw new Error('Language server exited unsuccessfully');
    console.log(JSON.stringify(result, null, 2));
  } catch (error) {
    throw timedOut ? new Error('Language server timed out') : error;
  } finally {
    clearTimeout(timeout);
    server.kill();
    await closed;
  }
}

const [operation, file, line, column, ...extra] = process.argv.slice(2);
const coordinate = (value) => /^\d+$/.test(value) && Number.isSafeInteger(Number(value)) && Number(value) > 0;
const valid = file && extra.length === 0 && (operation === 'diagnostics'
  ? line === undefined
  : positionMethods.has(operation) && coordinate(line) && coordinate(column));
if (!valid) {
  console.error('Usage: node lsp.mjs diagnostics FILE | node lsp.mjs {hover|definition} FILE LINE COLUMN');
  process.exitCode = 2;
} else {
  const position = line === undefined ? undefined : { line: Number(line) - 1, character: Number(column) - 1 };
  try {
    await inspect(operation, file, position);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
