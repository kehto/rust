// Rebuild with node crates/services/tests/llm/web.mjs /path/to/kehto/web
// after building kehto/web at cce65053597a0145130761c2a3689e3a4649d55d.
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const path = resolve(process.argv[2], 'packages/services/dist/index.js')
const {
  buildLlmProviderRequest, parseLlmProviderResponse, createLlmStreamAccumulator,
  countLlmImages, isJsonObjectText, LLM_PROVIDER_PRESETS,
} = await import(pathToFileURL(path))
const cases = []
const text = (value) => ({ type: 'text', text: value })
const user = { role: 'user', content: [text('What is the weather in Berlin?')] }
const system = { role: 'system', content: [text('Be brief.')] }
const image = { type: 'image', mimeType: 'image/png', data: 'iVBORw0KGgo=' }
const call = { type: 'toolCall', toolCallId: 'call_1', name: 'get_weather', arguments: { city: 'Berlin' } }
const assistant = { role: 'assistant', content: [{ type: 'thinking', text: 'omit' }, text('Checking.'), call] }
const result = { role: 'toolResult', toolCallId: 'call_1', toolName: 'get_weather', content: [text('18°C and clear')] }
const tools = [{ name: 'get_weather', description: 'Look up current weather', parameters: { type: 'object', properties: { city: { type: 'string' } } } }, { name: 'ping' }]
const inputs = { messages: [system, { role: 'user', content: [...user.content, image] }, assistant, result, user], tools }
const named = { type: 'tool', name: 'ping' }
const chat = 'openai-chat'
const responses = 'openai-responses'
const anthropic = 'anthropic-messages'
const gemini = 'gemini'
function build(protocol, request, extra = {}, stream = false) {
  const endpoint = { protocol, baseUrl: 'https://api.example.test/v1/', model: 'm-1', credential: 'fixture-key', ...extra }
  const http = buildLlmProviderRequest(endpoint, request, { stream })
  cases.push({ kind: 'request', endpoint, request, stream, expected: { ...http, body: JSON.parse(http.body) } })
}
for (const protocol of [chat, responses, anthropic, gemini]) {
  build(protocol, { ...inputs, toolChoice: named, temperature: 0.25, maxTokens: 100 }, { headers: { 'x-client': 'host' }, maxOutputTokens: 50 }, true)
  build(protocol, { messages: [system, user], format: 'json' })
  build(protocol, { ...inputs, toolChoice: 'auto' })
}
build(chat, { messages: [user, { role: 'assistant', content: [call] }, { ...result, isError: true }] }, { credentialHeader: 'api-key' })
build(responses, { ...inputs, toolChoice: 'required' }, { responses: { profile: 'chatgpt-sign-in', reasoningSummary: 'auto' } })
build(responses, { messages: [user, { role: 'assistant', content: [call, text('done')] }, { ...result, content: [image], isError: true }], tools }, { responses: { profile: 'chatgpt-sign-in', toolNamespace: { name: 'demo', description: 'Demo tools' } } })
build(anthropic, { messages: [user, assistant, { ...result, isError: true }], tools, toolChoice: 'required' })
build(gemini, { ...inputs, toolChoice: 'none' }, { model: 'models/astral 1' })
build(gemini, { messages: [user, { role: 'assistant', content: [call, { ...call, toolCallId: 'call_2', name: 'ping' }] }, { ...result, toolCallId: 'call_2', toolName: 'ping' }, result], tools, toolChoice: 'required' })
const choice = (delta, finish = null) => ({ choices: [{ index: 0, delta, finish_reason: finish }] })
const chatUsage = { prompt_tokens: 8, completion_tokens: 4, prompt_tokens_details: { cached_tokens: 2 }, completion_tokens_details: { reasoning_tokens: 3 } }
const responseUsage = { input_tokens: 6, output_tokens: 3, input_tokens_details: { cached_tokens: 4, cache_write_tokens: 1 }, output_tokens_details: { reasoning_tokens: 2 } }
const geminiUsage = { promptTokenCount: 6, candidatesTokenCount: 4, cachedContentTokenCount: 1, thoughtsTokenCount: 2 }
const functionCall = { id: call.toolCallId, name: call.name, args: call.arguments }
const responseCall = { type: 'function_call', call_id: call.toolCallId, name: call.name, arguments: JSON.stringify(call.arguments) }
const completion = { status: 'completed', output: [{ type: 'reasoning', summary: [{ text: 'summary' }], content: [{ text: 'reflection' }] }, { type: 'message', content: [{ type: 'output_text', text: 'checking' }] }, responseCall], usage: responseUsage }
function parse(protocol, json) {
  cases.push({ kind: 'parse', protocol, json, expected: parseLlmProviderResponse(protocol, json) })
}
parse(chat, { choices: [{ message: { reasoning_content: 'first', content: 'checking', tool_calls: [{ id: call.toolCallId, function: { name: call.name, arguments: responseCall.arguments } }] }, finish_reason: 'stop' }], usage: chatUsage })
parse(chat, { choices: [{ message: { content: 'partial', tool_calls: [{}] }, finish_reason: 'length' }] })
parse(chat, { choices: [{ message: { refusal: 'no' }, finish_reason: 'stop' }] })
parse(responses, completion)
parse(responses, { status: 'incomplete', incomplete_details: { reason: 'max_output_tokens' }, output: [responseCall] })
parse(anthropic, { content: [{ type: 'thinking', thinking: 'first' }, text('Hello'), text('!'), { type: 'tool_use', id: call.toolCallId, name: call.name, input: call.arguments }], stop_reason: 'tool_use', usage: { input_tokens: 6, output_tokens: 4, cache_read_input_tokens: 3, cache_creation_input_tokens: 5 } })
parse(gemini, { candidates: [{ content: { parts: [{ text: 'first', thought: true }, { text: 'Hello' }, { text: '!' }, { functionCall }] }, finishReason: 'STOP' }], usageMetadata: geminiUsage })
parse(gemini, { promptFeedback: { blockReason: 'SAFETY' } })
function stream(protocol, events) {
  const accumulator = createLlmStreamAccumulator(protocol)
  const blocks = events.map((event) => accumulator.push(event))
  cases.push({ kind: 'stream', protocol, events, blocks, expected: accumulator.finish() })
}
stream(chat, [
  choice({ reasoning: 'first' }),
  choice({ tool_calls: [{ index: 0, function: { arguments: '{"city":' } }] }),
  choice({ content: 'Checking.', tool_calls: [{ id: call.toolCallId, function: { name: call.name, arguments: '"Berlin"}' } }] }),
  choice({}, 'tool_calls'), { usage: chatUsage },
])
stream(anthropic, [
  { type: 'message_start', message: { usage: { input_tokens: 9, cache_read_input_tokens: 1 } } },
  { type: 'content_block_delta', index: 0, delta: { type: 'thinking_delta', thinking: 'first' } },
  { type: 'content_block_stop', index: 0 },
  { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: 'Checking.' } },
  { type: 'content_block_stop', index: 1 },
  { type: 'content_block_start', index: 2, content_block: { type: 'tool_use', id: 'tool1', name: 'ping' } },
  { type: 'content_block_stop', index: 2 },
  { type: 'content_block_start', index: 3, content_block: { type: 'tool_use', id: 'tool2', name: 'ping' } },
  { type: 'content_block_delta', index: 3, delta: { type: 'input_json_delta', partial_json: '{"v":1}' } },
  { type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: { output_tokens: 4 } },
  { type: 'message_stop' },
])
stream(gemini, [{ candidates: [{ content: { parts: [{ text: 'first', thought: true }, { text: 'Checking.' }, { functionCall }] } }] }, { candidates: [{ finishReason: 'STOP' }], usageMetadata: geminiUsage }])
stream(responses, [
  { type: 'response.reasoning_summary_text.delta', output_index: 0, summary_index: 0, delta: 'first' },
  { type: 'response.reasoning_summary_text.done', output_index: 0, summary_index: 0, text: 'first' },
  { type: 'response.reasoning_text.done', output_index: 0, content_index: 0, text: 'next' },
  { type: 'response.output_item.done', output_index: 0, item: { type: 'reasoning', summary: [{ text: 'first' }], content: [{ text: 'next' }] } },
  { type: 'response.output_text.delta', output_index: 1, content_index: 0, delta: 'Checking.' },
  { type: 'response.output_text.done', output_index: 1, content_index: 0, text: 'Checking.' },
  { type: 'response.output_item.done', output_index: 1, item: { type: 'message', content: [{ type: 'output_text', text: 'Checking.' }] } },
  { type: 'response.output_item.added', output_index: 2, item: responseCall },
  { type: 'response.function_call_arguments.delta', output_index: 2, delta: responseCall.arguments },
  { type: 'response.output_item.done', output_index: 2, item: responseCall },
  { type: 'response.completed', response: { usage: responseUsage } },
])
stream(responses, [{ type: 'response.completed', response: completion }])
for (const messages of [[system, user], [inputs.messages[1], assistant, { ...result, content: [image, image] }]]) {
  cases.push({ kind: 'images', messages, expected: countLlmImages(messages) })
}
for (const value of [' {"nested":[1,2]}\n', '{}', '[]', '1', 'null', '"one"', '{"partial":']) {
  cases.push({ kind: 'object', value, expected: isJsonObjectText(value) })
}
function capture(relative, data) {
  const file = new URL(relative, import.meta.url)
  if (process.argv.includes('--check')) {
    if (readFileSync(file, 'utf8') !== data) {
      throw new Error('Model provider fixtures differ from the built web package in ' + relative)
    }
    return
  }
  writeFileSync(file, data)
}
capture('web.jsonl', cases.map((row) => JSON.stringify(row)).join('\n') + '\n')
capture('../../src/llm/presets.json', JSON.stringify(LLM_PROVIDER_PRESETS, null, 2) + '\n')
