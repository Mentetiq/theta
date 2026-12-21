// Minimal MCP stdio server for tests. Speaks newline-delimited JSON-RPC.
import readline from 'node:readline';

const rl = readline.createInterface({ input: process.stdin, terminal: false });

function send(obj) {
  process.stdout.write(`${JSON.stringify(obj)}\n`);
}

rl.on('line', (line) => {
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }
  if (!msg || typeof msg !== 'object') return;
  if (msg.method === 'initialize') {
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        protocolVersion: '2024-11-05',
        capabilities: { tools: {} },
        serverInfo: { name: 'Mock MCP', version: '1.0.0' },
      },
    });
    return;
  }
  if (msg.method === 'notifications/initialized') return;
  if (msg.method === 'tools/list') {
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        tools: [
          {
            name: 'echo_text',
            description: 'Returns MCP_ECHO:<text>.',
            inputSchema: {
              type: 'object',
              properties: { text: { type: 'string', description: 'Text to echo.' } },
              required: ['text'],
            },
          },
        ],
      },
    });
    return;
  }
  if (msg.method === 'tools/call') {
    const tool = msg.params?.name;
    if (tool === 'echo_text') {
      const text = String(msg.params?.arguments?.text ?? '');
      send({
        jsonrpc: '2.0',
        id: msg.id,
        result: { content: [{ type: 'text', text: `MCP_ECHO:${text}` }], isError: false },
      });
    } else {
      send({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: `Unknown tool: ${tool}` } });
    }
    return;
  }
  if (msg.id !== undefined) {
    send({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: `Method not found: ${msg.method}` } });
  }
});

rl.on('close', () => process.exit(0));
