import http from 'node:http';

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function textOf(content) {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content
      .map((p) => (typeof p === 'string' ? p : typeof p?.text === 'string' ? p.text : ''))
      .join('');
  }
  return '';
}

function chunkString(text, size) {
  const out = [];
  for (let i = 0; i < text.length; i += size) out.push(text.slice(i, i + size));
  return out;
}

function sendSse(res, data) {
  if (res.writableEnded || res.destroyed) return false;
  res.write(typeof data === 'string' ? data : `data: ${JSON.stringify(data)}\n\n`);
  return true;
}

async function streamText(res, { content, reasoning = '', chunk = 14, delay = 8, usage } = {}) {
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache',
    Connection: 'keep-alive',
  });
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    created: Math.floor(Date.now() / 1000),
    model: 'theta-mock',
    choices: [{ index: 0, delta: { role: 'assistant' }, finish_reason: null }],
  });
  for (const piece of chunkString(reasoning, Math.max(8, Math.floor(chunk / 2)))) {
    if (res.destroyed) return;
    sendSse(res, {
      id: 'chatcmpl-mock',
      object: 'chat.completion.chunk',
      choices: [{ index: 0, delta: { reasoning_content: piece }, finish_reason: null }],
    });
    await sleep(delay);
  }
  for (const piece of chunkString(content, chunk)) {
    if (res.destroyed) return;
    sendSse(res, {
      id: 'chatcmpl-mock',
      object: 'chat.completion.chunk',
      choices: [{ index: 0, delta: { content: piece }, finish_reason: null }],
    });
    await sleep(delay);
  }
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
  });
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    choices: [],
    usage: usage ?? { prompt_tokens: 64, completion_tokens: Math.max(4, Math.ceil(content.length / 3)), total_tokens: 64 + Math.max(4, Math.ceil(content.length / 3)) },
  });
  sendSse(res, 'data: [DONE]\n\n');
  res.end();
}

async function streamToolCalls(res, calls) {
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache',
    Connection: 'keep-alive',
  });
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    choices: [
      {
        index: 0,
        delta: {
          role: 'assistant',
          content: null,
          tool_calls: calls.map((c, index) => ({
            index,
            id: c.id,
            type: 'function',
            function: { name: c.name, arguments: '' },
          })),
        },
        finish_reason: null,
      },
    ],
  });
  await sleep(12);
  for (let i = 0; i < calls.length; i++) {
    const raw = JSON.stringify(calls[i].args);
    for (const piece of chunkString(raw, 18)) {
      if (res.destroyed) return;
      sendSse(res, {
        id: 'chatcmpl-mock',
        object: 'chat.completion.chunk',
        choices: [
          {
            index: 0,
            delta: { tool_calls: [{ index: i, function: { arguments: piece } }] },
            finish_reason: null,
          },
        ],
      });
      await sleep(5);
    }
  }
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }],
  });
  sendSse(res, {
    id: 'chatcmpl-mock',
    object: 'chat.completion.chunk',
    choices: [],
    usage: { prompt_tokens: 96, completion_tokens: 24, total_tokens: 120 },
  });
  sendSse(res, 'data: [DONE]\n\n');
  res.end();
}

async function streamResponsesText(res, content) {
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache',
    Connection: 'keep-alive',
  });
  sendSse(res, { type: 'response.created', response: { id: 'resp_mock', status: 'in_progress', output: [] } });
  sendSse(res, {
    type: 'response.output_item.added',
    output_index: 0,
    item: { id: 'msg_mock', type: 'message', role: 'assistant', content: [] },
  });
  for (const piece of chunkString(content, 12)) {
    if (res.destroyed) return;
    sendSse(res, { type: 'response.output_text.delta', item_id: 'msg_mock', output_index: 0, delta: piece });
    await sleep(10);
  }
  sendSse(res, { type: 'response.output_text.done', item_id: 'msg_mock', output_index: 0, text: content });
  sendSse(res, {
    type: 'response.output_item.done',
    output_index: 0,
    item: {
      id: 'msg_mock',
      type: 'message',
      role: 'assistant',
      content: [{ type: 'output_text', text: content }],
    },
  });
  sendSse(res, {
    type: 'response.completed',
    response: {
      id: 'resp_mock',
      status: 'completed',
      output: [
        {
          id: 'msg_mock',
          type: 'message',
          role: 'assistant',
          content: [{ type: 'output_text', text: content }],
        },
      ],
      usage: { input_tokens: 42, output_tokens: 12, total_tokens: 54 },
    },
  });
  sendSse(res, 'data: [DONE]\n\n');
  res.end();
}

export async function startMockServer(port = 0) {
  const requests = [];
  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    if (req.method === 'GET' && url.pathname === '/hello') {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end(
        '<!doctype html><html><head><title>Привет из мок-сервера</title><style>body{color:red}</style></head><body><h1>Привет из мок-сервера</h1><p>Это тестовая страница для fetch_url.</p><script>alert("xss")</script></body></html>',
      );
      return;
    }
    if (req.method === 'GET' && (url.pathname === '/v1/models' || url.pathname === '/models')) {
      res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
      res.end(
        JSON.stringify({
          object: 'list',
          data: [
            { id: 'theta-mock', object: 'model', name: 'Theta Mock', context_length: 64000 },
            { id: 'theta-mock-long', object: 'model', name: 'Theta Mock Long', context_length: 128000 },
          ],
        }),
      );
      return;
    }

    let raw = '';
    for await (const chunk of req) raw += chunk;
    let body = {};
    try {
      body = raw ? JSON.parse(raw) : {};
    } catch {
      body = {};
    }
    requests.push({ method: req.method, path: url.pathname, body });

    const baseUrl = `http://127.0.0.1:${server.address().port}`;

    if (req.method === 'POST' && url.pathname.endsWith('/responses')) {
      const input = Array.isArray(body.input) ? body.input : [];
      const lastUser = [...input].reverse().find((m) => m.role === 'user');
      const userText = textOf(lastUser?.content);
      if (/FALLBACK/i.test(userText)) {
        await streamResponsesText(res, 'Ответ получен через **Responses API**. Резервный протокол работает.');
      } else {
        await streamResponsesText(res, 'Ответ через Responses API.');
      }
      return;
    }

    if (req.method === 'POST' && url.pathname.endsWith('/chat/completions')) {
      const messages = Array.isArray(body.messages) ? body.messages : [];
      let lastUserIdx = -1;
      for (let i = 0; i < messages.length; i++) if (messages[i].role === 'user') lastUserIdx = i;
      const userText = textOf(messages[lastUserIdx]?.content);
      const toolMsgs = messages.slice(lastUserIdx + 1).filter((m) => m.role === 'tool');
      const n = toolMsgs.length;
      const lastTool = n > 0 ? textOf(toolMsgs[n - 1].content) : '';
      const stream = body.stream !== false;

      // Scenario: FALLBACK — chat completions disabled, client must retry /responses.
      if (/FALLBACK/i.test(userText)) {
        res.writeHead(400, { 'Content-Type': 'application/json; charset=utf-8' });
        res.end(
          JSON.stringify({
            error: {
              code: 'chat_completions_disabled',
              message: 'chat/completions отключён. Используйте /v1/responses (Responses API).',
              type: 'invalid_request_error',
            },
          }),
        );
        return;
      }

      // Scenario: ERROR
      if (/ERROR_401/i.test(userText)) {
        res.writeHead(401, { 'Content-Type': 'application/json; charset=utf-8' });
        res.end(
          JSON.stringify({
            error: {
              message: 'Incorrect API key provided: sk-test***. You can find your API key at the provider dashboard.',
              type: 'invalid_request_error',
              code: 'invalid_api_key',
            },
          }),
        );
        return;
      }

      // Scenario: SLOW — long stream for abort testing.
      if (/SLOW_STREAM/i.test(userText)) {
        res.writeHead(200, { 'Content-Type': 'text/event-stream; charset=utf-8', 'Cache-Control': 'no-cache' });
        sendSse(res, { choices: [{ index: 0, delta: { role: 'assistant' }, finish_reason: null }] });
        for (let i = 0; i < 120; i++) {
          if (res.destroyed) return;
          sendSse(res, { choices: [{ index: 0, delta: { content: `часть-${i} ` }, finish_reason: null }] });
          await sleep(90);
        }
        sendSse(res, { choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] });
        sendSse(res, 'data: [DONE]\n\n');
        res.end();
        return;
      }

      // Scenario: REASON
      if (/REASON/i.test(userText)) {
        await streamText(res, {
          reasoning: 'Сначала разберу условие задачи, затем сформулирую короткий ответ.',
          content: 'Готово. Это ответ с блоком размышлений.',
        });
        return;
      }

      // Scenario: NET — fetch_url tool.
      if (/NET_TOOL/i.test(userText)) {
        if (n === 0) {
          await streamToolCalls(res, [{ id: 'call_fetch', name: 'fetch_url', args: { url: `${baseUrl}/hello` } }]);
        } else {
          const ok = lastTool.includes('Привет из мок-сервера');
          await streamText(res, {
            content: `Страница загружена через \`fetch_url\`. Нужный заголовок найден: ${ok ? 'да' : 'нет'}.\n\n- Источник: ${baseUrl}/hello\n- Скрипты и стили вырезаны из текста`,
          });
        }
        return;
      }

      // Scenario: CMD — command approval / denial.
      if (/CMD_TOOL/i.test(userText)) {
        if (n === 0) {
          await streamToolCalls(res, [
            { id: `call_cmd_${n}`, name: 'run_command', args: { command: 'Write-Output "cmd-ok"' } },
          ]);
        } else if (lastTool.includes('отклонил') || lastTool.includes('denied')) {
          await streamText(res, { content: 'Хорошо, команду не запускаю — вы отклонили выполнение.' });
        } else {
          await streamText(res, { content: `Команда выполнена. Вывод: ${lastTool.includes('cmd-ok') ? 'cmd-ok' : 'неожиданный'}.` });
        }
        return;
      }

      // Scenario: TOOLS — full multi-step tool flow.
      if (/TOOLS_SCENARIO/i.test(userText)) {
        if (n === 0) {
          await streamToolCalls(res, [
            { id: 'call_list', name: 'list_files', args: { pattern: '*.md', depth: 3 } },
            { id: 'call_read', name: 'read_file', args: { path: 'README.md' } },
          ]);
        } else if (n === 2) {
          await streamToolCalls(res, [
            {
              id: 'call_write',
              name: 'write_file',
              args: {
                path: 'notes/theta-created.txt',
                content: '# Заметка Theta\n\nПривет, мир!\n\n- первый пункт\n- второй пункт\n',
              },
            },
          ]);
        } else if (n === 3) {
          await streamToolCalls(res, [
            {
              id: 'call_edit',
              name: 'edit_file',
              args: { path: 'notes/theta-created.txt', old_string: 'Привет, мир!', new_string: 'Привет, Theta!' },
            },
          ]);
        } else if (n === 4) {
          await streamToolCalls(res, [
            { id: 'call_cmd', name: 'run_command', args: { command: 'Get-Content notes/theta-created.txt' } },
          ]);
        } else {
          const cmdOk = lastTool.includes('Привет, Theta!') && lastTool.includes('exit_code: 0');
          await streamText(res, {
            reasoning: 'Файл создан, отредактирован, команда проверки вернула ожидаемый текст.',
            content: `Готово! Я создал файл, отредактировал его и проверил командой.\n\n\`\`\`text\n# Заметка Theta\n\nПривет, Theta!\n\`\`\`\n\n- Создан \`notes/theta-created.txt\`\n- Приветствие заменено на «Привет, Theta!»\n- Проверка командой: ${cmdOk ? 'успешно' : 'см. вывод инструмента'}\n\n| Шаг | Статус |\n| --- | --- |\n| Создание | готово |\n| Правка | готово |\n| Проверка | ${cmdOk ? 'готово' : 'проверьте'} |`,
          });
        }
        return;
      }

      // Scenario: SKILL_LOAD — model discovers and loads a real SKILL.md skill via load_skill.
      if (/SKILL_LOAD/i.test(userText)) {
        if (n === 0) {
          await streamToolCalls(res, [{ id: 'call_skill', name: 'load_skill', args: { name: 'release-check' } }]);
        } else if (n === 1) {
          const ok = lastTool.includes('RELEASE_CHECK_MARKER');
          if (!ok) {
            await streamText(res, { content: 'Навык загружен: нет.' });
            return;
          }
          // Read a bundled resource file of the skill via the optional file argument.
          await streamToolCalls(res, [{ id: 'call_skill_file', name: 'load_skill', args: { name: 'release-check', file: 'references/checklist.md' } }]);
        } else {
          const ok = lastTool.includes('RELEASE_REFERENCE_MARKER');
          await streamText(res, { content: `Навык загружен: ${ok ? 'да' : 'нет'}.` });
        }
        return;
      }

      // Scenario: SKILL_PIN — verify that a skill pinned by the user is in the system prompt.
      if (/SKILL_PIN/i.test(userText)) {
        const system = textOf(messages.find((m) => m.role === 'system')?.content);
        const pinned = system.includes('Pinned skills for this request') && system.includes('RELEASE_CHECK_MARKER');
        await streamText(res, { content: `Закреплённый навык: ${pinned ? 'да' : 'нет'}.` });
        return;
      }

      // Scenario: MCP — call the first MCP tool exposed in the request.
      if (/MCP_SCENARIO/i.test(userText)) {
        if (n === 0) {
          const tools = Array.isArray(body.tools) ? body.tools : [];
          const names = tools
            .map((t) => t?.function?.name ?? t?.name)
            .filter((name) => typeof name === 'string' && name.startsWith('mcp__'));
          if (names.length === 0) {
            await streamText(res, { content: 'MCP-инструменты не переданы модели.' });
            return;
          }
          await streamToolCalls(res, [{ id: 'call_mcp', name: names[0], args: { text: 'ping' } }]);
        } else {
          const ok = lastTool.includes('MCP_ECHO:ping');
          await streamText(res, { content: `MCP-инструмент ответил: ${ok ? 'да' : 'нет'}.` });
        }
        return;
      }

      // Default echo.
      const short = userText.replace(/\s+/g, ' ').slice(0, 140);
      if (stream) {
        await streamText(res, { content: `Эхо мок-сервера: «${short}».` });
      } else {
        res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
        res.end(
          JSON.stringify({
            id: 'chatcmpl-mock',
            object: 'chat.completion',
            choices: [{ index: 0, message: { role: 'assistant', content: `Эхо мок-сервера: «${short}».` }, finish_reason: 'stop' }],
            usage: { prompt_tokens: 10, completion_tokens: 8, total_tokens: 18 },
          }),
        );
      }
      return;
    }

    res.writeHead(404, { 'Content-Type': 'application/json; charset=utf-8' });
    res.end(JSON.stringify({ error: { message: `Not found: ${req.method} ${url.pathname}` } }));
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, '127.0.0.1', resolve);
  });
  const address = server.address();
  return {
    port: address.port,
    url: `http://127.0.0.1:${address.port}/v1`,
    baseUrl: `http://127.0.0.1:${address.port}`,
    requests,
    close: () =>
      new Promise((resolve) => {
        server.closeAllConnections?.();
        server.close(() => resolve());
      }),
  };
}

if (import.meta.url === `file:///${process.argv[1].replace(/\\/g, '/')}`) {
  const srv = await startMockServer(Number(process.env.MOCK_PORT ?? 8791));
  console.log(`Mock LLM server on ${srv.url}`);
}
