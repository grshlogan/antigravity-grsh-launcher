// @ts-check
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import {
  EDIT_TOOLS,
  FILE_READ_TOOLS,
  SHELL_TOOLS,
  WEB_TOOLS,
  classifyToolCategory,
  classifyToolOutputSubsplit,
  cleanPromptTitleSanitized,
  describeToolCallSanitized,
  isToolsetMutationTool,
  sanitizeDisplayText,
} from '../tools.mjs';

import {
  DEFAULT_TTL_MS,
  SURVIVAL_BINS,
  TTL_WARM_OUTLIER_MAX_MS,
  attributeCacheBreak,
  buildCacheDiagnostics,
  computeTtlRemainingSec,
  estimateTtlProfile,
} from '../cache.mjs';

import { detectAndSummarizeCompactions } from '../compaction.mjs';

import {
  allocateProportionally,
  analyzeSessionTranscript,
  readTranscriptJsonl,
} from '../context.mjs';

/**
 * Helper to write a temporary transcript JSONL file inside `os.tmpdir()` and run `fn(path)`.
 * Always cleans up the temporary directory afterward.
 * @param {Array<Record<string, any> | string>} lines
 * @param {(transcriptPath: string) => void} fn
 */
function withTempTranscript(lines, fn) {
  const dir = mkdtempSync(join(tmpdir(), 'ag-usage-s2-'));
  const filePath = join(dir, 'transcript.jsonl');
  try {
    const body = lines
      .map((l) => (typeof l === 'string' ? l : JSON.stringify(l)))
      .join('\n');
    writeFileSync(filePath, `${body}\n`, 'utf-8');
    fn(filePath);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * Assert exact sum invariant for the 11 category keys against `current_tokens`.
 * @param {Record<string, number>} categories
 * @param {number} expectedTotal
 */
function assertCategorySumExact(categories, expectedTotal) {
  const expectedKeys = [
    'systemPrompt',
    'mcpTools',
    'skills',
    'userMessages',
    'assistant',
    'thinking',
    'files',
    'terminal',
    'web',
    'summary',
    'unexposedBaseline',
  ];
  assert.deepEqual(Object.keys(categories).sort(), [...expectedKeys].sort());
  let sum = 0;
  for (const k of expectedKeys) {
    assert.equal(Number.isInteger(categories[k]), true, `category ${k} must be an integer`);
    assert.ok(categories[k] >= 0, `category ${k} must be non-negative`);
    sum += categories[k];
  }
  assert.equal(sum, expectedTotal, `sum(categories)=${sum} must equal current_tokens=${expectedTotal}`);
}

/**
 * Assert a string is sanitized, well-formed Unicode, and <= maxLen code points.
 * @param {string} str
 * @param {number} [maxLen]
 */
function assertDisplayStringSafe(str, maxLen = 64) {
  assert.equal(typeof str, 'string');
  assert.equal(str.isWellFormed(), true, 'string must not contain lone UTF-16 surrogates');
  assert.ok(Array.from(str).length <= maxLen, `expected <= ${maxLen} code points, got ${Array.from(str).length}: ${str}`);
}

// ============================================================================
// 1. tools.mjs tests
// ============================================================================

test('tools.mjs: tool sets, classifyToolCategory, classifyToolOutputSubsplit, isToolsetMutationTool', () => {
  assert.equal(FILE_READ_TOOLS.has('read_file'), true);
  assert.equal(SHELL_TOOLS.has('run_command'), true);
  assert.equal(WEB_TOOLS.has('search_web'), true);
  assert.equal(EDIT_TOOLS.has('edit_file'), true);

  // Category classification
  assert.equal(classifyToolCategory('read_file', { Path: 'E:\\DEV\\repo\\src\\main.rs' }), 'files');
  assert.equal(classifyToolCategory('read_file', { Path: 'E:\\DEV\\repo\\skills\\rust\\SKILL.md' }), 'skills');
  assert.equal(classifyToolCategory('view_file', { AbsolutePath: '/Users/dev/.agents/skills/demo/guide.md' }), 'skills');
  assert.equal(classifyToolCategory('grep_search', { SearchPath: 'E:\\DEV\\repo' }), 'files');
  assert.equal(classifyToolCategory('run_command', { CommandLine: 'cargo test' }), 'terminal');
  assert.equal(classifyToolCategory('manage_task', { Action: 'list' }), 'terminal');
  assert.equal(classifyToolCategory('search_web', { query: 'gpui' }), 'web');
  assert.equal(classifyToolCategory('browser', { url: 'https://example.com' }), 'web');
  assert.equal(classifyToolCategory('call_mcp_tool', { ServerName: 'figma' }), 'mcpTools');
  assert.equal(classifyToolCategory('edit_file', { Path: 'a.js' }), 'mcpTools');

  // 5-way tool output subsplit
  assert.equal(classifyToolOutputSubsplit('run_command'), 'command');
  assert.equal(classifyToolOutputSubsplit('read_terminal'), 'command');
  assert.equal(classifyToolOutputSubsplit('read_file'), 'file_read');
  assert.equal(classifyToolOutputSubsplit('view_code_item'), 'file_read');
  assert.equal(classifyToolOutputSubsplit('grep_search'), 'search');
  assert.equal(classifyToolOutputSubsplit('find_by_name'), 'search');
  assert.equal(classifyToolOutputSubsplit('list_dir'), 'search');
  assert.equal(classifyToolOutputSubsplit('search_web'), 'search');
  assert.equal(classifyToolOutputSubsplit('call_mcp_tool'), 'mcp');
  assert.equal(classifyToolOutputSubsplit('read_resource'), 'mcp');
  assert.equal(classifyToolOutputSubsplit('list_resources'), 'mcp');
  assert.equal(classifyToolOutputSubsplit('mcp_github_get_issue'), 'mcp');
  assert.equal(classifyToolOutputSubsplit('figma__get_design_context'), 'mcp');
  assert.equal(classifyToolOutputSubsplit('edit_file'), 'other');
  assert.equal(classifyToolOutputSubsplit('read_url_content'), 'other');
  assert.equal(classifyToolOutputSubsplit(''), 'other');

  // Toolset mutation detection
  assert.equal(isToolsetMutationTool('install_plugin'), true);
  assert.equal(isToolsetMutationTool('enable_mcp_server'), true);
  assert.equal(isToolsetMutationTool('disable_marketplace_app'), true);
  assert.equal(isToolsetMutationTool('load_tool'), true);
  assert.equal(isToolsetMutationTool('connect_skill_pack'), true);
  assert.equal(isToolsetMutationTool('read_file'), false);
  assert.equal(isToolsetMutationTool('call_mcp_tool'), false);
  assert.equal(isToolsetMutationTool('read_resource'), false);
  assert.equal(isToolsetMutationTool('list_resources'), false);
  assert.equal(isToolsetMutationTool('run_command'), false);
});

test('tools.mjs: strict sanitization strips XML, secrets, URL queries/userinfo, paths, and truncates safely', () => {
  const dirtyPrompt =
    '<CONTEXT_SUMMARY>old private summary</CONTEXT_SUMMARY>\n' +
    '<USER_REQUEST>Debug https://alice:pass123@api.example.com/v1/run?api_key=sk-1234567890abcdef#top ' +
    'with Bearer eyJhbGciOiJIUzI1NiJ9.payload12345.sig99999 and AIzaSyD1234567890abcd ' +
    '--token=mysecret99 KEY=val123 mail bob@secret.org C:\\Users\\Admin\\private\\secret.rs</USER_REQUEST>\n' +
    '<ADDITIONAL_METADATA>{"cwd":"C:\\Users\\Admin\\Desktop"}</ADDITIONAL_METADATA>' +
    '<USER_SETTINGS_CHANGE>{"model":"foo"}</USER_SETTINGS_CHANGE>';

  const title = cleanPromptTitleSanitized(dirtyPrompt, 64);
  assertDisplayStringSafe(title, 64);
  assert.equal(title.includes('old private summary'), false);
  assert.equal(title.includes('ADDITIONAL_METADATA'), false);
  assert.equal(title.includes('USER_REQUEST'), false);
  assert.equal(title.includes('alice:pass123'), false);
  assert.equal(title.includes('api_key='), false);
  assert.equal(title.includes('sk-1234567890'), false);
  assert.equal(title.includes('#top'), false);
  assert.equal(title.includes('eyJhbGci'), false);
  assert.equal(title.includes('AIzaSyD'), false);
  assert.equal(title.includes('mysecret99'), false);
  assert.equal(title.includes('bob@secret.org'), false);
  assert.equal(title.includes('C:\\Users\\Admin'), false);
  assert.equal(title.startsWith('Debug https://api.example.com/v1/run'), true);

  // Separate checks for each secret pattern within the 64-char window
  const s1 = sanitizeDisplayText('cmd --token=secret123 OPENAI_API_KEY=sk-proj-abcdefghij1234 mail a@b.co', 64);
  assert.equal(s1.includes('secret123'), false);
  assert.equal(s1.includes('sk-proj-'), false);
  assert.equal(s1.includes('a@b.co'), false);
  assert.equal(s1.includes('[redacted]'), true);
  assert.equal(s1.includes('[email]'), true);

  const s2 = sanitizeDisplayText('Read /Users/alice/workspace/secret/config.toml and C:\\Users\\Bob\\app.mjs', 64);
  assert.equal(s2.includes('/Users/alice'), false);
  assert.equal(s2.includes('C:\\Users\\Bob'), false);
  assert.equal(s2.includes('config.toml'), true);
  assert.equal(s2.includes('app.mjs'), true);

  // Avoid false positive redaction on normal English words containing auth/key
  const s3 = sanitizeDisplayText('author: Alice keyword: search', 64);
  assert.equal(s3, 'author: Alice keyword: search');

  // Code-point-safe truncation with astral plane emoji (never split UTF-16 surrogates)
  const emojiText = '🚀'.repeat(70);
  const truncatedEmoji = sanitizeDisplayText(emojiText, 64);
  assertDisplayStringSafe(truncatedEmoji, 64);
  assert.equal(Array.from(truncatedEmoji).length, 64);
  assert.equal(truncatedEmoji.endsWith('…'), true);

  // describeToolCallSanitized never emits raw paths or secrets
  const fileDesc = describeToolCallSanitized({
    name: 'read_file',
    args: { Path: 'C:\\Users\\SecretUser\\project\\skills\\demo\\SKILL.md', StartLine: 1, EndLine: 50 },
  });
  assertDisplayStringSafe(fileDesc.label, 64);
  assertDisplayStringSafe(fileDesc.detail, 64);
  assert.equal(fileDesc.label, 'demo/SKILL.md:1-50');
  assert.equal(fileDesc.detail.includes('SecretUser'), false);

  const cmdDesc = describeToolCallSanitized({
    name: 'run_command',
    args: {
      CommandLine: 'curl -H "Authorization: Bearer supersecrettoken123" https://u:p@host.io/p?k=1',
      toolSummary: 'Fetch API with KEY=secretval',
    },
  });
  assertDisplayStringSafe(cmdDesc.label, 64);
  assertDisplayStringSafe(cmdDesc.detail, 64);
  assert.equal(cmdDesc.label.includes('secretval'), false);
  assert.equal(cmdDesc.detail.includes('supersecrettoken123'), false);
  assert.equal(cmdDesc.detail.includes('u:p@'), false);
  assert.equal(cmdDesc.detail.includes('?k=1'), false);
});

// ============================================================================
// 2. allocateProportionally & readTranscriptJsonl tests
// ============================================================================

test('context.mjs: allocateProportionally exact integer remainder goes to largest weight', () => {
  const res1 = allocateProportionally(100, { a: 1, b: 2, c: 1 }, 'a', ['a', 'b', 'c']);
  assert.equal(res1.a + res1.b + res1.c, 100);
  assert.deepEqual(res1, { a: 25, b: 50, c: 25 });

  // Uneven split: 10 across { a: 1, b: 5, c: 1 } -> floors: a=1, b=7, c=1 (sum=9), remainder +1 -> b=8
  const res2 = allocateProportionally(10, { a: 1, b: 5, c: 1 }, 'a', ['a', 'b', 'c']);
  assert.equal(res2.a + res2.b + res2.c, 10);
  assert.deepEqual(res2, { a: 1, b: 8, c: 1 });

  // Zero weights -> fallbackKey gets exact total
  const res3 = allocateProportionally(42, { a: 0, b: 0 }, 'b', ['a', 'b']);
  assert.deepEqual(res3, { a: 0, b: 42 });

  // Zero total -> all 0
  const res4 = allocateProportionally(0, { a: 5, b: 10 }, 'a', ['a', 'b']);
  assert.deepEqual(res4, { a: 0, b: 0 });
});

test('context.mjs: readTranscriptJsonl ignores blank/torn lines and guards sentinel tokens > 1e9', () => {
  assert.deepEqual(readTranscriptJsonl(join(tmpdir(), 'definitely-missing-file-s2.jsonl')), []);

  withTempTranscript(
    [
      '',
      { step_index: 1, type: 'USER_INPUT', content: 'hi' },
      '   ',
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        input_tokens: 18446744073709551615, // sentinel u64::MAX -> must become 0
        cache_read_tokens: 2_500_000_000, // > 1e9 -> must become 0
        output_tokens: 300,
      },
      {
        step_index: 3,
        type: 'PLANNER_RESPONSE',
        input_tokens: 1200,
        cache_read_tokens: 800,
        output_tokens: 200,
      },
      '{"step_index": 4, "type": "PLANNER_RESPONSE", "input_tok', // torn trailing line
    ],
    (filePath) => {
      const steps = readTranscriptJsonl(filePath);
      assert.equal(steps.length, 3);
      assert.equal(steps[1].input_tokens, 0);
      assert.equal(steps[1].cache_read_tokens, 0);
      assert.equal(steps[1].output_tokens, 300);
      assert.equal(steps[2].input_tokens, 1200);
      assert.equal(steps[2].cache_read_tokens, 800);
    },
  );
});

// ============================================================================
// 3. context.mjs: 10 categories + unexposedBaseline, subsplit, hogs, turns, fallbacks
// ============================================================================

test('context.mjs: turn 1 assigns only exposed text and puts unexposed remainder in unexposedBaseline (never fabricates systemPrompt/mcpTools)', () => {
  const t0 = Date.parse('2026-12-20T10:00:00Z');
  withTempTranscript(
    [
      {
        step_index: 0,
        type: 'USER_INPUT',
        created_at: new Date(t0).toISOString(),
        content: '<USER_REQUEST>Explain this project</USER_REQUEST>',
      },
      {
        step_index: 1,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 400,
        content: 'Sure, here is an overview.',
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-turn1',
        transcriptPath,
        nowMs: t0 + 10_000,
      });
      const cb = res.context_breakdown;
      assert.equal(cb.current_tokens, 20_000);
      assertCategorySumExact(cb.categories, 20_000);
      assert.equal(cb.categories.systemPrompt, 0, 'must NOT fabricate systemPrompt without transcript text');
      assert.equal(cb.categories.mcpTools, 0, 'must NOT fabricate mcpTools without transcript text');
      assert.ok(cb.categories.userMessages > 0 && cb.categories.userMessages < 100);
      assert.equal(cb.categories.unexposedBaseline, 20_000 - cb.categories.userMessages);
    },
  );
});

test('context.mjs: full 10-category attribution, 5-way tool_output_subsplit (UTF-8 bytes), sanitized top_hogs, DB reconciliation & nested turns', () => {
  const t0 = Date.parse('2026-12-20T10:00:00Z');
  const largeFileBody = 'const x = 1;\n'.repeat(240); // ~3120 bytes -> ~975 est tok
  const skillBody = '# Skill Guide\nUse careful rust patterns.\n'.repeat(60); // ~2460 bytes
  const cmdOutput = '测试输出日志行\n'.repeat(160); // multi-byte UTF-8 CJK!
  const webOutput = 'Search result snippet about GPUI.\n'.repeat(80);
  const mcpOutput = '{"nodes":[{"id":"1:2","name":"Card"}]}\n'.repeat(80);
  const editResult = 'Edited file successfully.\n'.repeat(40);
  const editArgsContent = 'export function helper() { return 42; }\n'.repeat(30);

  withTempTranscript(
    [
      {
        step_index: 0,
        type: 'SYSTEM_MESSAGE',
        created_at: new Date(t0).toISOString(),
        content: 'Explicit workspace instruction block '.repeat(20),
      },
      {
        step_index: 1,
        type: 'USER_INPUT',
        created_at: new Date(t0 + 1000).toISOString(),
        content:
          '<USER_REQUEST>Inspect repo with Bearer secret_token_abcdef123456</USER_REQUEST><ADDITIONAL_METADATA>{"cwd":"C:\\Users\\Alice"}</ADDITIONAL_METADATA>',
      },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 2000).toISOString(),
        model: 'claude-sonnet-4-6',
        input_tokens: 15_000,
        cache_read_tokens: 0,
        output_tokens: 600,
        content: 'Reading files and running tools.',
        thinking: 'Plan to inspect main file, skill, terminal, web, mcp, and edit.',
        tool_calls: [
          { name: 'read_file', args: { Path: 'C:\\Users\\Alice\\repo\\src\\main.rs', StartLine: 1, EndLine: 200 } },
          { name: 'read_file', args: { Path: 'C:\\Users\\Alice\\repo\\skills\\rust\\SKILL.md' } },
          {
            name: 'run_command',
            args: {
              CommandLine: 'cargo test --token=supersecret999 https://u:p@ci.local/job?k=secret',
              toolSummary: 'Run cargo test KEY=abc123',
            },
          },
          { name: 'search_web', args: { query: 'gpui docs email admin@corp.org' } },
          { name: 'call_mcp_tool', args: { ServerName: 'figma', ToolName: 'get_design_context' } },
          { name: 'edit_file', args: { Path: 'C:\\Users\\Alice\\repo\\src\\helper.mjs', Replacement: editArgsContent } },
        ],
      },
      { step_index: 3, type: 'TOOL_RESULT', created_at: new Date(t0 + 3000).toISOString(), content: largeFileBody },
      { step_index: 4, type: 'TOOL_RESULT', created_at: new Date(t0 + 3100).toISOString(), content: skillBody },
      { step_index: 5, type: 'TOOL_RESULT', created_at: new Date(t0 + 3200).toISOString(), content: cmdOutput },
      { step_index: 6, type: 'TOOL_RESULT', created_at: new Date(t0 + 3300).toISOString(), content: webOutput },
      { step_index: 7, type: 'TOOL_RESULT', created_at: new Date(t0 + 3400).toISOString(), content: mcpOutput },
      { step_index: 8, type: 'TOOL_RESULT', created_at: new Date(t0 + 3500).toISOString(), content: editResult },
      {
        step_index: 9,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 25_000).toISOString(),
        model: 'claude-sonnet-4-6',
        input_tokens: 10_000,
        cache_read_tokens: 15_000,
        output_tokens: 350,
        content: 'Done inspecting everything.',
      },
      {
        step_index: 10,
        type: 'USER_INPUT',
        created_at: new Date(t0 + 40_000).toISOString(),
        content: '<USER_REQUEST>Now summarize changes</USER_REQUEST>',
      },
      {
        step_index: 11,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 45_000).toISOString(),
        model: 'claude-sonnet-4-6',
        input_tokens: 1_500,
        cache_read_tokens: 24_500,
        output_tokens: 250,
        content: 'Summary complete.',
      },
    ],
    (transcriptPath) => {
      const dbSteps = [
        {
          step_index: 2,
          ts_ms: t0 + 2000,
          model_id: 'claude-sonnet-4-6',
          model_display: 'Claude Sonnet 4.6',
          fresh_input: 5_000,
          cache_write: 10_000,
          cache_read: 0,
          visible_output: 400,
          thinking: 200,
          billed_output: 600,
          total_tokens: 15_600,
          context_tokens: 15_000,
          ttft_ms: 420,
          decode_ms: 1800,
          latency_ms: 2220,
          tps_e2e: 270.3,
          tps_decode: 333.3,
          speed_regime_used: 'decode',
          filter_reason: null,
        },
        {
          step_index: 9,
          ts_ms: t0 + 25_000,
          model_id: 'claude-sonnet-4-6',
          model_display: 'Claude Sonnet 4.6',
          fresh_input: 8_000,
          cache_write: 2_000,
          cache_read: 15_000,
          visible_output: 250,
          thinking: 100,
          billed_output: 350,
          total_tokens: 25_350,
          context_tokens: 25_000,
          ttft_ms: 310,
          decode_ms: 1400,
          latency_ms: 1710,
          tps_e2e: 204.7,
          tps_decode: 250.0,
          speed_regime_used: 'decode',
          filter_reason: null,
        },
        {
          step_index: 11,
          ts_ms: t0 + 45_000,
          model_id: 'claude-sonnet-4-6',
          model_display: 'Claude Sonnet 4.6',
          fresh_input: 1_500,
          cache_write: 0,
          cache_read: 24_500,
          visible_output: 200,
          thinking: 50,
          billed_output: 250,
          total_tokens: 26_250,
          context_tokens: 26_000,
          ttft_ms: 280,
          decode_ms: 1100,
          latency_ms: 1380,
          tps_e2e: 181.2,
          tps_decode: 227.3,
          speed_regime_used: 'decode',
          filter_reason: null,
        },
      ];

      const res = analyzeSessionTranscript({
        sessionId: 'sess-full',
        transcriptPath,
        dbSteps,
        nowMs: t0 + 60_000,
      });

      const cb = res.context_breakdown;
      assert.equal(cb.session_id, 'sess-full');
      assert.equal(cb.current_tokens, 26_000);
      assertCategorySumExact(cb.categories, 26_000);

      // Every observed category got positive tokens
      assert.ok(cb.categories.systemPrompt > 0);
      assert.ok(cb.categories.unexposedBaseline > 0);
      assert.ok(cb.categories.files > 0);
      assert.ok(cb.categories.skills > 0);
      assert.ok(cb.categories.terminal > 0);
      assert.ok(cb.categories.web > 0);
      assert.ok(cb.categories.mcpTools > 0);
      assert.ok(cb.categories.userMessages > 0);
      assert.ok(cb.categories.assistant > 0);
      assert.ok(cb.categories.thinking > 0);

      // 5-way tool_output_subsplit sums to total tool-output tokens and populates all 5 buckets
      const sub = cb.tool_output_subsplit;
      const totalToolTokens =
        cb.categories.files +
        cb.categories.skills +
        cb.categories.terminal +
        cb.categories.web +
        cb.categories.mcpTools;
      assert.equal(
        sub.command + sub.file_read + sub.search + sub.mcp + sub.other,
        totalToolTokens,
      );
      assert.ok(sub.command > 0);
      assert.ok(sub.file_read > 0);
      assert.ok(sub.search > 0);
      assert.ok(sub.mcp > 0);
      assert.ok(sub.other > 0);

      // top_hogs: ranked descending, <= 8, strictly sanitized, zero raw prose or secrets
      assert.ok(cb.top_hogs.length >= 5 && cb.top_hogs.length <= 8);
      for (let i = 0; i < cb.top_hogs.length; i++) {
        const hog = cb.top_hogs[i];
        assertDisplayStringSafe(hog.label, 64);
        assertDisplayStringSafe(hog.detail, 64);
        assertDisplayStringSafe(hog.tool, 64);
        assert.ok(hog.tokens_est >= 50);
        assert.equal(hog.label.includes('supersecret999'), false);
        assert.equal(hog.detail.includes('supersecret999'), false);
        assert.equal(hog.detail.includes('Users\\Alice'), false);
        assert.equal(hog.detail.includes('admin@corp.org'), false);
        assert.equal(hog.detail.includes('?k=secret'), false);
        assert.equal(hog.detail.includes('u:p@'), false);
        if (i > 0) {
          assert.ok(cb.top_hogs[i - 1].tokens_est >= hog.tokens_est, 'top_hogs must be sorted descending');
        }
      }

      // Nested turns[] grouping and DB reconciliation
      assert.equal(res.turns.length, 2);
      assert.equal(res.turns[0].turn_number, 1);
      assertDisplayStringSafe(res.turns[0].prompt_title, 64);
      assert.equal(res.turns[0].prompt_title.includes('secret_token_abcdef123456'), false);
      assert.equal(res.turns[0].steps.length, 2);
      assert.equal(res.turns[0].steps[0].cache_write, 10_000);
      assert.equal(res.turns[0].steps[0].ttft_ms, 420);
      assert.equal(res.turns[0].steps[0].delta_context, 15_000);
      assert.equal(res.turns[0].steps[1].delta_context, 10_000);

      assert.equal(res.turns[1].turn_number, 2);
      assert.equal(res.turns[1].prompt_title, 'Now summarize changes');
      assert.equal(res.turns[1].steps.length, 1);
      assert.equal(res.turns[1].steps[0].context_tokens, 26_000);
      assert.equal(res.turns[1].steps[0].delta_context, 1_000);
    },
  );
});

test('context.mjs: CHECKPOINT compaction, implicit shrink, and missing-transcript fallback preserve exact sum invariant', () => {
  const t0 = Date.parse('2026-12-20T11:00:00Z');

  // 1) Explicit CHECKPOINT + post-compaction turn + implicit shrink
  withTempTranscript(
    [
      { step_index: 0, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Start task' },
      {
        step_index: 1,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 50_000,
        cache_read_tokens: 0,
        output_tokens: 500,
      },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 20_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 60_000,
        cache_read_tokens: 50_000,
        output_tokens: 500,
      },
      {
        step_index: 3,
        type: 'CHECKPOINT',
        status: 'DONE',
        created_at: new Date(t0 + 25_000).toISOString(),
        output_tokens: 3_500,
        content: 'Compacted summary text',
      },
      {
        step_index: 4,
        type: 'USER_INPUT',
        created_at: new Date(t0 + 26_000).toISOString(),
        content: 'Continue after checkpoint',
      },
      {
        step_index: 5,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 30_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 28_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      // Grow to 100k then implicitly shrink to 40k (< 70%)
      {
        step_index: 6,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 50_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 72_000,
        cache_read_tokens: 28_000,
        output_tokens: 400,
      },
      {
        step_index: 7,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 70_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 40_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-compact',
        transcriptPath,
        nowMs: t0 + 80_000,
      });
      assert.equal(res.context_breakdown.current_tokens, 40_000);
      assertCategorySumExact(res.context_breakdown.categories, 40_000);
      assert.equal(res.compactions.length, 2);
      // Compaction 1: explicit CHECKPOINT (110k -> 28k)
      assert.equal(res.compactions[0].before_tokens, 110_000);
      assert.equal(res.compactions[0].after_tokens, 28_000);
      assert.equal(res.compactions[0].summary_tokens, 3_500);
      // Compaction 2: implicit shrink (100k -> 40k)
      assert.equal(res.compactions[1].before_tokens, 100_000);
      assert.equal(res.compactions[1].after_tokens, 40_000);
      assert.equal(res.compactions[1].freed_tokens, 60_000);
      assert.equal(res.compactions[1].freed_pct, 60);
    },
  );

  // 2) Missing transcript fallback with dbSteps
  const missingPath = join(tmpdir(), 'nonexistent-transcript-s2-fallback.jsonl');
  const fallbackRes = analyzeSessionTranscript({
    sessionId: 'sess-db-only',
    transcriptPath: missingPath,
    modelId: 'gemini-2.5-pro',
    modelDisplay: 'Gemini 2.5 Pro',
    nowMs: t0 + 400_000,
    dbSteps: [
      {
        step_index: 1,
        ts_ms: t0,
        model_id: 'gemini-2.5-pro',
        fresh_input: 30_000,
        cache_write: 0,
        cache_read: 0,
        visible_output: 300,
        thinking: 100,
        billed_output: 400,
        total_tokens: 30_400,
      },
      {
        step_index: 2,
        ts_ms: t0 + 360_000, // 6m gap -> TTL expired against 5m prior!
        model_id: 'gemini-2.5-pro',
        fresh_input: 35_000,
        cache_write: 0,
        cache_read: 0,
        visible_output: 200,
        thinking: 50,
        billed_output: 250,
        total_tokens: 35_250,
      },
    ],
  });

  const fb = fallbackRes.context_breakdown;
  assert.equal(fb.current_tokens, 35_000);
  assertCategorySumExact(fb.categories, 35_000);
  assert.equal(fb.categories.unexposedBaseline, 35_000);
  assert.equal(fb.categories.systemPrompt, 0);
  assert.equal(fb.categories.userMessages, 0);
  assert.deepEqual(fb.tool_output_subsplit, { command: 0, file_read: 0, search: 0, mcp: 0, other: 0 });
  assert.deepEqual(fb.top_hogs, []);
  assert.equal(fallbackRes.cache_diagnostics.ttl_expired, 1);
  assert.equal(fallbackRes.cache_diagnostics.wasted_tokens_est, 30_000);
  assert.equal(fallbackRes.turns.length, 2);
  assert.equal(fallbackRes.turns[0].turn_number, 1);
  assert.equal(fallbackRes.turns[0].steps.length, 1);
  assert.equal(fallbackRes.turns[1].turn_number, 2);
  assert.equal(fallbackRes.turns[1].steps.length, 1);
  assert.equal(fallbackRes.turns[1].steps[0].cache_event, 'ttl_expired');
});

// ============================================================================
// 4. cache.mjs tests: attribution, MAP TTL learning, countdown, 8-bin survival
// ============================================================================

test('cache.mjs: attributeCacheBreak detects all causes, priority, PREFIX_BREAK_KINDS, and sanitization', () => {
  // Rewind
  const rewind = attributeCacheBreak({
    between: [{ type: 'USER_INPUT', step_index: 3, content: 'edited earlier prompt' }],
    prevToolCalls: [],
    prevStepIndex: 10,
  });
  assert.equal(rewind.kind, 'rewind');
  assert.equal(rewind.isPrefixMutation, true);
  assertDisplayStringSafe(rewind.label, 64);
  assertDisplayStringSafe(rewind.detail, 64);

  // Skill load
  const skill = attributeCacheBreak({
    between: [],
    prevToolCalls: [{ name: 'read_file', args: { Path: 'C:\\Users\\Secret\\skills\\cf\\SKILL.md' } }],
    prevStepIndex: 5,
  });
  assert.equal(skill.kind, 'skill');
  assert.equal(skill.isPrefixMutation, true);
  assert.equal(skill.label.includes('cf/SKILL.md'), true);
  assert.equal(skill.detail.includes('Secret'), false);

  // Toolset mutation
  const tools = attributeCacheBreak({
    between: [],
    prevToolCalls: [{ name: 'enable_mcp_server', args: {} }],
    prevStepIndex: 5,
  });
  assert.equal(tools.kind, 'tools');
  assert.equal(tools.isPrefixMutation, true);

  // System message (must not leak raw secret body)
  const sys = attributeCacheBreak({
    between: [{ type: 'SYSTEM_MESSAGE', content: '<SYSTEM_MESSAGE>Plan mode is on secret KEY=abc123</SYSTEM_MESSAGE>' }],
    prevToolCalls: [],
    prevStepIndex: 5,
  });
  assert.equal(sys.kind, 'system_message');
  assert.equal(sys.isPrefixMutation, true);
  assert.equal(sys.label.includes('abc123'), false);
  assert.equal(sys.detail.includes('abc123'), false);

  // Harness reprompt
  const reprompt = attributeCacheBreak({
    between: [{ type: 'USER_INPUT', content: 'You did not call any tools, please continue.' }],
    prevToolCalls: [],
    prevStepIndex: 5,
  });
  assert.equal(reprompt.kind, 'reprompt');
  assert.equal(reprompt.isPrefixMutation, true);

  // Plan mode toggle takes priority over normal user message
  const plan = attributeCacheBreak({
    between: [{ type: 'USER_INPUT', step_index: 6, content: 'Proceed' }],
    prevToolCalls: [{ name: 'exit_plan_mode', args: {} }],
    prevStepIndex: 5,
  });
  assert.equal(plan.kind, 'plan_mode');
  assert.equal(plan.isPrefixMutation, true);

  // API error takes priority over normal user message
  const err = attributeCacheBreak({
    between: [
      { type: 'ERROR_MESSAGE', content: '503 upstream' },
      { type: 'USER_INPUT', step_index: 6, content: 'Retry' },
    ],
    prevToolCalls: [],
    prevStepIndex: 5,
  });
  assert.equal(err.kind, 'error');
  assert.equal(err.isPrefixMutation, true);

  // Normal user message (not a prefix mutation)
  const user = attributeCacheBreak({
    between: [{ type: 'USER_INPUT', step_index: 8, content: '<USER_REQUEST>Next question sk-1234567890abcdef</USER_REQUEST>' }],
    prevToolCalls: [],
    prevStepIndex: 5,
  });
  assert.equal(user.kind, 'user');
  assert.equal(user.isPrefixMutation, false);
  assert.equal(user.detail.includes('sk-1234567890'), false);

  // Unknown
  const unk = attributeCacheBreak({ between: [], prevToolCalls: [], prevStepIndex: 5 });
  assert.equal(unk.kind, 'unknown');
  assert.equal(unk.isPrefixMutation, false);
});

test('cache.mjs: estimateTtlProfile (prior vs learned, fixed vs variable), computeTtlRemainingSec, and buildCacheDiagnostics', () => {
  const now = Date.parse('2026-12-20T12:00:00Z');

  // < 2 samples -> prior
  const priorRes = estimateTtlProfile([{ gapMs: 120_000, warm: true, observedAtMs: now }], { nowMs: now });
  assert.equal(priorRes.source, 'prior');
  assert.equal(priorRes.ttlMs, DEFAULT_TTL_MS);
  assert.equal(priorRes.sampleCount, 1);

  // Warm-only lower-bound stretch > 0.85 * prior -> learned
  const lbRes = estimateTtlProfile(
    [
      { gapMs: 360_000, warm: true, observedAtMs: now - 1000 },
      { gapMs: 420_000, warm: true, observedAtMs: now },
    ],
    { nowMs: now, priorMs: 300_000 },
  );
  assert.equal(lbRes.source, 'learned');
  assert.ok(lbRes.ttlMs > 420_000);

  // Sharp fixed 10-minute TTL (~600s)
  const fixedObs = [
    { gapMs: 180_000, warm: true, observedAtMs: now - 10_000 },
    { gapMs: 300_000, warm: true, observedAtMs: now - 8_000 },
    { gapMs: 450_000, warm: true, observedAtMs: now - 6_000 },
    { gapMs: 540_000, warm: true, observedAtMs: now - 4_000 },
    { gapMs: 660_000, warm: false, observedAtMs: now - 3_000 },
    { gapMs: 720_000, warm: false, observedAtMs: now - 2_000 },
    { gapMs: 900_000, warm: false, observedAtMs: now - 1_000 },
  ];
  const fixedRes = estimateTtlProfile(fixedObs, { nowMs: now, priorMs: 300_000 });
  assert.equal(fixedRes.source, 'learned');
  assert.equal(fixedRes.regime, 'fixed');
  assert.ok(fixedRes.ttlMs >= 500_000 && fixedRes.ttlMs <= 700_000, `expected ~600s, got ${fixedRes.ttlMs}`);

  // Variable regime (overlapping warm & cold gaps)
  const varObs = [
    { gapMs: 120_000, warm: false, observedAtMs: now - 4_000 },
    { gapMs: 300_000, warm: true, observedAtMs: now - 3_000 },
    { gapMs: 400_000, warm: false, observedAtMs: now - 2_000 },
    { gapMs: 500_000, warm: true, observedAtMs: now - 1_000 },
  ];
  const varRes = estimateTtlProfile(varObs, { nowMs: now });
  assert.equal(varRes.source, 'learned');
  assert.equal(varRes.regime, 'variable');

  // Countdown helper
  assert.equal(computeTtlRemainingSec(now - 100_000, 300_000, now, false), 200);
  assert.equal(computeTtlRemainingSec(now - 400_000, 300_000, now, false), 0);
  assert.equal(computeTtlRemainingSec(now - 100_000, 300_000, now, true), null);
  assert.equal(computeTtlRemainingSec(null, 300_000, now, false), null);

  // buildCacheDiagnostics classifies all 5 miss buckets + wasted_tokens_est + 8-bin survival_curve
  const records = [
    // ttl_expired (gap >= 300s), wasted = min(20000, 22000) - 1000 = 19000
    { ctx: 22_000, cacheRead: 1_000, prevSameCtx: 20_000, gapMs: 320_000 },
    // likely_ttl_expired (240s <= gap < 300s), wasted = min(20000, 21000) - 0 = 20000
    { ctx: 21_000, cacheRead: 0, prevSameCtx: 20_000, gapMs: 250_000 },
    // evicted (gap < 240s), wasted = min(10000, 12000) - 500 = 9500
    { ctx: 12_000, cacheRead: 500, prevSameCtx: 10_000, gapMs: 90_000 },
    // unknown (gap == null), wasted = min(8000, 9000) - 0 = 8000
    { ctx: 9_000, cacheRead: 0, prevSameCtx: 8_000, gapMs: null },
    // prefix_mutated, wasted = min(15000, 16000) - 1000 = 14000
    { ctx: 16_000, cacheRead: 1_000, prevSameCtx: 15_000, gapMs: 20_000, cache_event: 'prefix_mutated' },
    // warm hit in 0-1m bin (not a bust)
    { ctx: 18_000, cacheRead: 15_000, prevSameCtx: 16_000, gapMs: 30_000 },
    // small context < 4096 ignored
    { ctx: 3_000, cacheRead: 0, prevSameCtx: 2_000, gapMs: 500_000 },
  ];

  const diag = buildCacheDiagnostics(records, [], { ttlMs: 300_000 });
  assert.equal(diag.ttl_expired, 1);
  assert.equal(diag.likely_ttl_expired, 1);
  assert.equal(diag.evicted, 1);
  assert.equal(diag.unknown, 1);
  assert.equal(diag.prefix_mutated, 1);
  assert.equal(diag.wasted_tokens_est, 19_000 + 20_000 + 9_500 + 8_000 + 14_000);
  assert.equal(diag.survival_curve.length, SURVIVAL_BINS.length);
  assert.deepEqual(
    diag.survival_curve.map((b) => b.bin),
    ['0-1m', '1-2m', '2-3m', '3-4m', '4-5m', '5-10m', '10-15m', '>15m'],
  );
  // 0-1m had 1 warm hit -> 100%
  assert.deepEqual(diag.survival_curve[0], { bin: '0-1m', hit_rate: 100, samples: 1 });
  // 1-2m had 1 cold miss (90s evicted, retention 5% < 10%) -> 0%
  assert.deepEqual(diag.survival_curve[1], { bin: '1-2m', hit_rate: 0, samples: 1 });
  // 4-5m had 1 cold miss (250s likely_ttl_expired, retention 0%) -> 0%
  assert.deepEqual(diag.survival_curve[4], { bin: '4-5m', hit_rate: 0, samples: 1 });
  // 5-10m had 1 cold miss (320s ttl_expired, retention 5%) -> 0%
  assert.deepEqual(diag.survival_curve[5], { bin: '5-10m', hit_rate: 0, samples: 1 });
  // Empty bins have finite 0.0 hit_rate and 0 samples
  assert.deepEqual(diag.survival_curve[7], { bin: '>15m', hit_rate: 0, samples: 0 });
});

test('context.mjs + cache.mjs integration: skill/rewind/toolset busts attribute to prefix_mutated without polluting TTL', () => {
  const t0 = Date.parse('2026-12-20T13:00:00Z');
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Start' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 200,
        tool_calls: [{ name: 'read_file', args: { Path: 'E:\\repo\\skills\\deploy\\SKILL.md' } }],
      },
      { step_index: 3, type: 'TOOL_RESULT', created_at: new Date(t0 + 2000).toISOString(), content: 'skill text '.repeat(50) },
      // Bust #1: skill loaded -> prefix_mutated
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 40_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 21_000,
        cache_read_tokens: 500,
        output_tokens: 200,
        tool_calls: [{ name: 'enable_mcp_server', args: { ServerName: 'git' } }],
      },
      { step_index: 5, type: 'TOOL_RESULT', created_at: new Date(t0 + 41_000).toISOString(), content: 'ok' },
      // Bust #2: toolset mutation -> prefix_mutated
      {
        step_index: 6,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 80_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 22_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
      // Rewind: user input step_index 3 < prevStepIndex 6
      { step_index: 3, type: 'USER_INPUT', created_at: new Date(t0 + 120_000).toISOString(), content: 'Edited earlier prompt' },
      // Bust #3: rewind -> prefix_mutated
      {
        step_index: 7,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 125_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
      // Bust #4: unattributed miss after 6m -> ttl_expired (adds 1 cold TTL observation)
      {
        step_index: 8,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 490_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-cache-int',
        transcriptPath,
        nowMs: t0 + 500_000,
      });

      assert.equal(res.cache_diagnostics.prefix_mutated, 3);
      assert.equal(res.cache_diagnostics.ttl_expired, 1);
      assert.equal(res.cache_diagnostics.evicted, 0);
      // Only the genuine TTL expiry (step 8) should enter ttl_observations, NOT the 3 prefix mutations!
      assert.equal(res.ttl_observations.length, 1);
      assert.equal(res.ttl_observations[0].warm, false);

      const allSteps = res.turns.flatMap((t) => t.steps);
      assert.equal(allSteps[1].cache_event, 'prefix_mutated');
      assert.equal(allSteps[1].cache_cause_label.includes('Skill loaded'), true);
      assert.equal(allSteps[2].cache_event, 'prefix_mutated');
      assert.equal(allSteps[2].cache_cause_label, 'Tool set changed');
      assert.equal(allSteps[3].cache_event, 'prefix_mutated');
      assert.equal(allSteps[3].cache_cause_label, 'Rewind / edit');
      assert.equal(allSteps[4].cache_event, 'ttl_expired');
    },
  );
});

// ============================================================================
// 5. compaction.mjs tests: CHECKPOINT, implicit shrink, recovery_turns, compact_roi
// ============================================================================

test('compaction.mjs: learns steady-state D, computes recovery_turns, ignores model switch, and summarizes compact_roi', () => {
  const t0 = Date.parse('2026-12-20T14:00:00Z');
  /** @type {Array<Record<string, any>>} */
  const series = [];
  // 0..19: steady growth of +2000 tokens/turn on model A (warmup 0..9, steady 10..19 -> D = 2000)
  for (let i = 0; i < 20; i++) {
    series.push({
      step_index: i,
      ts_ms: t0 + i * 10_000,
      model_id: 'claude-opus-4-6',
      context_tokens: 20_000 + i * 2_000, // reaches 58_000 at step 19
    });
  }
  // Explicit CHECKPOINT between step 19 (58k) and step 21 (15k)
  const checkpoints = [
    {
      step_index: 20,
      ts_ms: t0 + 200_000,
      before_tokens: 58_000,
      summary_tokens: 3_000,
    },
  ];
  // 20..32 (13 post-compaction steps, span = 12 >= 10): rapid rediscovery at +3500/turn
  // Expected recovery_turns = round((12*3500 - 12*2000) / 2000) = round(18000 / 2000) = 9
  for (let j = 0; j <= 12; j++) {
    series.push({
      step_index: 21 + j,
      ts_ms: t0 + (21 + j) * 10_000,
      model_id: 'claude-opus-4-6',
      context_tokens: 15_000 + j * 3_500, // ends at 57_000
    });
  }

  const res = detectAndSummarizeCompactions(series, checkpoints, {
    effectiveLimit: 256_000,
    compactWarnPct: 75,
  });

  assert.equal(res.compactions.length, 1);
  assert.equal(res.compactions[0].before_tokens, 58_000);
  assert.equal(res.compactions[0].after_tokens, 15_000);
  assert.equal(res.compactions[0].freed_tokens, 43_000);
  assert.equal(res.compactions[0].freed_pct, 74.14);
  assert.equal(res.compactions[0].summary_tokens, 3_000);
  assert.equal(res.compactions[0].recovery_turns, 9);

  assert.equal(res.compact_roi.events_count, 1);
  assert.equal(res.compact_roi.avg_freed_pct, 74.14);
  assert.equal(res.compact_roi.growth_per_turn, 3_500);
  assert.ok(res.compact_roi.est_turns_left !== null && res.compact_roi.est_turns_left > 0);
  assert.equal(res.compact_roi.recommend_compact, false);

  // Model switch drop (model A 120k -> model B 40k) must NOT be misclassified as implicit compaction
  const modelSwitchSeries = [
    { step_index: 1, ts_ms: t0, model_id: 'claude-opus-4-6', context_tokens: 120_000 },
    { step_index: 2, ts_ms: t0 + 10_000, model_id: 'gemini-2.5-pro', context_tokens: 40_000 },
    { step_index: 3, ts_ms: t0 + 20_000, model_id: 'gemini-2.5-pro', context_tokens: 50_000 },
    { step_index: 4, ts_ms: t0 + 30_000, model_id: 'gemini-2.5-pro', context_tokens: 60_000 },
  ];
  const msRes = detectAndSummarizeCompactions(modelSwitchSeries, [], {
    effectiveLimit: 256_000,
    compactWarnPct: 75,
  });
  assert.equal(msRes.compactions.length, 0);
  assert.equal(msRes.compact_roi.growth_per_turn, 10_000);
  // Target = 256000 * 0.75 = 192000; (192000 - 60000) / 10000 = 13.2 -> ceil = 14
  assert.equal(msRes.compact_roi.est_turns_left, 14);
  assert.equal(msRes.compact_roi.recommend_compact, false);

  // Above compactWarnPct -> recommend_compact = true, est_turns_left = null
  const highFillRes = detectAndSummarizeCompactions(
    [
      { step_index: 1, context_tokens: 180_000 },
      { step_index: 2, context_tokens: 190_000 },
      { step_index: 3, context_tokens: 200_000 },
    ],
    [],
    { effectiveLimit: 256_000, compactWarnPct: 75 },
  );
  assert.equal(highFillRes.compact_roi.recommend_compact, true);
  assert.equal(highFillRes.compact_roi.est_turns_left, null);

  // Too few turns since compaction (< 3) -> est_turns_left = null, recovery_turns = null
  const shortAfterCompact = detectAndSummarizeCompactions(
    [
      { step_index: 1, context_tokens: 100_000 },
      { step_index: 2, context_tokens: 25_000 }, // implicit compaction (< 70k)
      { step_index: 3, context_tokens: 30_000 },
    ],
    [],
    { effectiveLimit: 256_000, compactWarnPct: 75 },
  );
  assert.equal(shortAfterCompact.compactions.length, 1);
  assert.equal(shortAfterCompact.compactions[0].recovery_turns, null);
  assert.equal(shortAfterCompact.compact_roi.est_turns_left, null);
});

test('edge cases: cookie/proxy redaction, recency-weighted TTL, pending CHECKPOINT, cycleOptimumTarget, and >200 turns cap', () => {
  // 1) Cookie, Proxy-Authorization, socks5 userinfo, and <SYSTEM_MESSAGE> stripping
  const proxyClean = sanitizeDisplayText(
    'Proxy-Authorization: Basic dXNlcjpwYXNz Cookie: sid=secret123; a=1 socks5://alice:pw@127.0.0.1:7890',
    120,
  );
  assert.equal(proxyClean.includes('dXNlcjpwYXNz'), false);
  assert.equal(proxyClean.includes('secret123'), false);
  assert.equal(proxyClean.includes('alice:pw'), false);
  assert.equal(proxyClean.includes('socks5://127.0.0.1:7890'), true);

  const sysStripped = cleanPromptTitleSanitized(
    '<SYSTEM_MESSAGE>internal secret instructions</SYSTEM_MESSAGE> Fix parser',
    64,
  );
  assert.equal(sysStripped, 'Fix parser');

  // 2) Recency weighting: recent 10m TTL observations outweigh 60-day-old 2m observations
  const now = Date.parse('2026-12-20T16:00:00Z');
  const dayMs = 86_400_000;
  const agedObs = [
    { gapMs: 90_000, warm: true, observedAtMs: now - 60 * dayMs },
    { gapMs: 150_000, warm: false, observedAtMs: now - 60 * dayMs },
    { gapMs: 180_000, warm: false, observedAtMs: now - 60 * dayMs },
    { gapMs: 420_000, warm: true, observedAtMs: now - 10_000 },
    { gapMs: 500_000, warm: true, observedAtMs: now - 8_000 },
    { gapMs: 660_000, warm: false, observedAtMs: now - 4_000 },
    { gapMs: 720_000, warm: false, observedAtMs: now - 2_000 },
  ];
  const agedProfile = estimateTtlProfile(agedObs, { nowMs: now, priorMs: 300_000 });
  assert.equal(agedProfile.source, 'learned');
  assert.ok(agedProfile.ttlMs >= 450_000, `recent 10m observations must dominate aged 2m ones, got ${agedProfile.ttlMs}`);

  // 3) Pending CHECKPOINT at end of transcript + priorObservations -> learned TTL & null countdown
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(now - 60_000).toISOString(), content: 'Work' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(now - 50_000).toISOString(),
        model: 'claude-opus-4-6',
        input_tokens: 90_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      {
        step_index: 3,
        type: 'CHECKPOINT',
        status: 'DONE',
        created_at: new Date(now - 10_000).toISOString(),
        output_tokens: 4_000,
        content: 'Summary of conversation',
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-pending-cp',
        transcriptPath,
        nowMs: now,
        priorObservations: [
          { modelKey: 'claude-opus-4-6', gapMs: 400_000, warm: true, observedAtMs: now - 5_000 },
          { modelKey: 'claude-opus-4-6', gapMs: 650_000, warm: false, observedAtMs: now - 2_000 },
        ],
      });
      assertCategorySumExact(
        res.context_breakdown.categories,
        res.context_breakdown.current_tokens,
      );
      assert.equal(res.context_breakdown.ttl_remaining_sec, null);
      assert.equal(res.context_breakdown.ttl_source, 'learned');
      assert.equal(res.compactions.length, 1);
      assert.equal(res.compactions[0].summary_tokens, 4_000);
    },
  );

  // 4) Learned cycleOptimumTarget recommends compact on 512k window below 75% warn threshold
  const steady512 = [];
  for (let i = 0; i < 16; i++) {
    steady512.push({
      step_index: i,
      ts_ms: now + i * 10_000,
      model_id: 'gemini-3-pro',
      context_tokens: 240_000 + i * 1_500, // ends at 262_500 (~51.3% < 75%)
    });
  }
  const roi512 = detectAndSummarizeCompactions(steady512, [], {
    effectiveLimit: 512_000,
    compactWarnPct: 75,
  });
  assert.equal(roi512.compact_roi.recommend_compact, true);
  assert.equal(roi512.compact_roi.est_turns_left, null);

  // 5) Slow growth > 200 turns away -> est_turns_left = null
  const slowSeries = [
    { step_index: 1, context_tokens: 10_000 },
    { step_index: 2, context_tokens: 10_100 },
    { step_index: 3, context_tokens: 10_200 },
    { step_index: 4, context_tokens: 10_300 },
  ];
  const slowRoi = detectAndSummarizeCompactions(slowSeries, [], {
    effectiveLimit: 256_000,
    compactWarnPct: 75,
  });
  assert.equal(slowRoi.compact_roi.growth_per_turn, 100);
  assert.equal(slowRoi.compact_roi.est_turns_left, null);
});

// ============================================================================
// 6. Regression tests: ttl_warn_sec vs priorMs, effort_switch with DB steps,
//    and DB-only fallback per-step turn grouping
// ============================================================================

test('regression: ttl_warn_sec = 60 does NOT alter priorMs = 300_000 TTL classification (main & fallback)', () => {
  const t0 = Date.parse('2026-12-20T18:00:00Z');

  // 120s gap with cold miss: against 300s prior (0.8 * 300s = 240s), 120s MUST be "evicted",
  // NOT "ttl_expired" (which would wrongly happen if ttl_warn_sec=60 were used as priorMs).
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Start' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1_000).toISOString(),
        model: 'claude-sonnet-4-6',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
      {
        step_index: 3,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 121_000).toISOString(), // 120s gap
        model: 'claude-sonnet-4-6',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 200,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-ttl-warn-main',
        transcriptPath,
        ttlWarnSec: 60,
        nowMs: t0 + 221_000, // 100s after last turn -> 200s remaining against 300s prior
      });
      assert.equal(res.cache_diagnostics.evicted, 1);
      assert.equal(res.cache_diagnostics.ttl_expired, 0);
      assert.equal(res.turns[0].steps[1].cache_event, 'evicted');
      assert.equal(res.context_breakdown.ttl_remaining_sec, 200);
      assert.equal(res.context_breakdown.ttl_source, 'prior');
    },
  );

  // Same check on DB-only fallback path (missing transcript.jsonl)
  const fallbackRes = analyzeSessionTranscript({
    sessionId: 'sess-ttl-warn-fallback',
    transcriptPath: join(tmpdir(), 'missing-ttl-warn-fallback.jsonl'),
    modelId: 'gemini-2.5-pro',
    ttlWarnSec: 60,
    nowMs: t0 + 221_000,
    dbSteps: [
      {
        step_index: 2,
        ts_ms: t0 + 1_000,
        model_id: 'gemini-2.5-pro',
        fresh_input: 20_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
      {
        step_index: 4,
        ts_ms: t0 + 121_000, // 120s gap -> evicted under 300s prior
        model_id: 'gemini-2.5-pro',
        fresh_input: 21_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
    ],
  });
  assert.equal(fallbackRes.cache_diagnostics.evicted, 1);
  assert.equal(fallbackRes.cache_diagnostics.ttl_expired, 0);
  assert.equal(fallbackRes.turns.length, 2);
  assert.equal(fallbackRes.turns[1].steps[0].cache_event, 'evicted');
  assert.equal(fallbackRes.context_breakdown.ttl_remaining_sec, 200);
});

test('regression: effort_switch detection with DB steps (gemini-4-carbon-high -> gemini-4-carbon-xhigh) and per-step fallback turns', () => {
  const t0 = Date.parse('2026-12-20T19:00:00Z');

  // 1) Transcript + normalized DB steps preserving raw_model_id with effort suffix
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Analyze code' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1_000).toISOString(),
        model: 'gemini-4-carbon',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 30_000).toISOString(),
        model: 'gemini-4-carbon',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-effort-db-raw',
        transcriptPath,
        nowMs: t0 + 40_000,
        dbSteps: [
          {
            step_index: 2,
            ts_ms: t0 + 1_000,
            raw_model_id: 'gemini-4-carbon-high',
            model_id: 'gemini-4-carbon',
            model_display: 'Gemini 4 Carbon',
            fresh_input: 20_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
          {
            step_index: 4,
            ts_ms: t0 + 30_000,
            raw_model_id: 'gemini-4-carbon-xhigh',
            model_id: 'gemini-4-carbon',
            model_display: 'Gemini 4 Carbon',
            fresh_input: 21_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
        ],
      });
      const steps = res.turns.flatMap((t) => t.steps);
      assert.equal(steps.length, 2);
      assert.equal(steps[1].cache_event, 'effort_switch');
      assert.equal(steps[1].wasted_tokens_est, 0);
      assert.equal(res.cache_diagnostics.evicted, 0);
      assert.equal(res.cache_diagnostics.ttl_expired, 0);
      assert.equal(res.cache_diagnostics.wasted_tokens_est, 0);
    },
  );

  // 2) Transcript has effort suffix while DB step has bare normalized model_id
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Analyze again' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1_000).toISOString(),
        model: 'gemini-4-carbon-high',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 30_000).toISOString(),
        model: 'gemini-4-carbon-xhigh',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-effort-transcript-fallback',
        transcriptPath,
        nowMs: t0 + 40_000,
        dbSteps: [
          {
            step_index: 2,
            ts_ms: t0 + 1_000,
            model_id: 'gemini-4-carbon',
            fresh_input: 20_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
          {
            step_index: 4,
            ts_ms: t0 + 30_000,
            model_id: 'gemini-4-carbon',
            fresh_input: 21_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
        ],
      });
      const steps = res.turns.flatMap((t) => t.steps);
      assert.equal(steps[1].cache_event, 'effort_switch');
      assert.equal(res.cache_diagnostics.evicted, 0);
    },
  );

  // 3) DB-only fallback: effort_switch detected from raw_model_id AND 3 DB steps become 3 separate turns
  const fbRes = analyzeSessionTranscript({
    sessionId: 'sess-effort-fallback',
    transcriptPath: join(tmpdir(), 'missing-effort-fallback.jsonl'),
    nowMs: t0 + 60_000,
    dbSteps: [
      {
        step_index: 2,
        ts_ms: t0 + 1_000,
        raw_model_id: 'gemini-4-carbon-high',
        model_id: 'gemini-4-carbon',
        fresh_input: 20_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
      {
        step_index: 4,
        ts_ms: t0 + 25_000,
        raw_model_id: 'gemini-4-carbon-xhigh',
        model_id: 'gemini-4-carbon',
        fresh_input: 21_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
      {
        step_index: 6,
        ts_ms: t0 + 35_000,
        raw_model_id: 'gemini-4-carbon-xhigh',
        model_id: 'gemini-4-carbon',
        fresh_input: 1_000,
        cache_read: 20_500,
        visible_output: 200,
        thinking: 0,
      },
    ],
  });
  assert.equal(fbRes.turns.length, 3);
  assert.deepEqual(
    fbRes.turns.map((t) => t.turn_number),
    [1, 2, 3],
  );
  assert.equal(fbRes.turns[1].steps[0].cache_event, 'effort_switch');
  assert.equal(fbRes.cache_diagnostics.evicted, 0);
});

test('cache.mjs v1.2: excludes >25m warm outliers from TTL fit, preserves raw survival_curve, and computes 75% safeTtlMs', () => {
  assert.equal(TTL_WARM_OUTLIER_MAX_MS, 1_500_000);
  const now = Date.parse('2026-12-20T20:00:00Z');
  const expectedSafe = (ttlMs, sharpness) =>
    Math.min(ttlMs, Math.max(60_000, Math.round((ttlMs / 1000) * Math.pow((1 - 0.75) / 0.75, 1 / sharpness)) * 1000));

  // 1) Prior source returns safeTtlMs === ttlMs
  const priorRes = estimateTtlProfile([{ gapMs: 120_000, warm: true, observedAtMs: now }], { nowMs: now, priorMs: 300_000 });
  assert.equal(priorRes.source, 'prior');
  assert.equal(priorRes.safeTtlMs, priorRes.ttlMs);

  // 2) coldCount === 0 learned branch also computes 75% safeTtlMs
  const warmOnlyRes = estimateTtlProfile(
    [
      { gapMs: 360_000, warm: true, observedAtMs: now - 2_000 },
      { gapMs: 420_000, warm: true, observedAtMs: now },
    ],
    { nowMs: now, priorMs: 300_000 },
  );
  assert.equal(warmOnlyRes.source, 'learned');
  assert.equal(warmOnlyRes.safeTtlMs, expectedSafe(warmOnlyRes.ttlMs, warmOnlyRes.sharpness));
  assert.ok(warmOnlyRes.safeTtlMs >= 60_000 && warmOnlyRes.safeTtlMs <= warmOnlyRes.ttlMs);

  // 3) 40m warm outlier is excluded from MAP fit; 40m cold observation is retained
  const baseObs = [
    { gapMs: 180_000, warm: true, observedAtMs: now - 10_000 },
    { gapMs: 300_000, warm: true, observedAtMs: now - 8_000 },
    { gapMs: 420_000, warm: true, observedAtMs: now - 6_000 },
    { gapMs: 540_000, warm: false, observedAtMs: now - 4_000 },
    { gapMs: 600_000, warm: false, observedAtMs: now - 2_000 },
  ];
  const baseProfile = estimateTtlProfile(baseObs, { nowMs: now, priorMs: 300_000 });
  const warmOutlierObs = [...baseObs, { gapMs: 40 * 60_000, warm: true, observedAtMs: now - 1_000 }];
  const withWarmOutlier = estimateTtlProfile(warmOutlierObs, { nowMs: now, priorMs: 300_000 });
  assert.equal(withWarmOutlier.sampleCount, baseProfile.sampleCount);
  assert.equal(withWarmOutlier.ttlMs, baseProfile.ttlMs);
  assert.equal(withWarmOutlier.safeTtlMs, baseProfile.safeTtlMs);
  assert.equal(withWarmOutlier.safeTtlMs, expectedSafe(withWarmOutlier.ttlMs, withWarmOutlier.sharpness));

  const coldOutlierObs = [...baseObs, { gapMs: 40 * 60_000, warm: false, observedAtMs: now - 1_000 }];
  const withColdOutlier = estimateTtlProfile(coldOutlierObs, { nowMs: now, priorMs: 300_000 });
  assert.equal(withColdOutlier.sampleCount, baseProfile.sampleCount + 1);
  assert.equal(withColdOutlier.safeTtlMs, expectedSafe(withColdOutlier.ttlMs, withColdOutlier.sharpness));

  // 4) Raw survival_curve from buildCacheDiagnostics still counts the 40m warm sample in '>15m'
  const diag = buildCacheDiagnostics([], warmOutlierObs, { nowMs: now, priorMs: 300_000 });
  const gt15 = diag.survival_curve.find((b) => b.bin === '>15m');
  assert.deepEqual(gt15, { bin: '>15m', hit_rate: 100, samples: 1 });
});

test('v1.5 §12.2: Gemini 4 Neon (High) -> Gemini Neon (XHigh) triggers effort_switch (not model_switch) and preserves model_effort / orchestrator_role', () => {
  const t0 = Date.parse('2026-12-20T21:00:00Z');

  // 1) Transcript path with display-style aliases (no DB steps)
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Inspect Neon' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1_000).toISOString(),
        model: 'Gemini 4 Neon (High)',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 25_000).toISOString(),
        model: 'Gemini Neon (XHigh)',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-neon-alias-effort',
        transcriptPath,
        nowMs: t0 + 40_000,
      });
      const steps = res.turns.flatMap((t) => t.steps);
      assert.equal(steps.length, 2);
      assert.equal(steps[0].model_display, 'Gemini 4 Neon');
      assert.equal(steps[0].model_effort, 'high');
      assert.equal(steps[0].orchestrator_role, '');
      assert.equal(steps[1].model_display, 'Gemini 4 Neon');
      assert.equal(steps[1].model_effort, 'xhigh');
      assert.equal(steps[1].cache_event, 'effort_switch');
      assert.equal(steps[1].wasted_tokens_est, 0);
      assert.equal(res.cache_diagnostics.evicted, 0);
      assert.equal(res.cache_diagnostics.ttl_expired, 0);
    },
  );

  // 2) Transcript + DB steps passing model_effort & orchestrator_role through
  withTempTranscript(
    [
      { step_index: 1, type: 'USER_INPUT', created_at: new Date(t0).toISOString(), content: 'Plan with Neon' },
      {
        step_index: 2,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 1_000).toISOString(),
        model: 'gemini-4-neon',
        input_tokens: 20_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
      {
        step_index: 4,
        type: 'PLANNER_RESPONSE',
        status: 'DONE',
        created_at: new Date(t0 + 25_000).toISOString(),
        model: 'gemini-4-neon',
        input_tokens: 21_000,
        cache_read_tokens: 0,
        output_tokens: 300,
      },
    ],
    (transcriptPath) => {
      const res = analyzeSessionTranscript({
        sessionId: 'sess-neon-db-role',
        transcriptPath,
        nowMs: t0 + 40_000,
        dbSteps: [
          {
            step_index: 2,
            ts_ms: t0 + 1_000,
            raw_model_id: 'Gemini 4 Neon (High)',
            model_id: 'gemini-4-neon',
            model_display: 'Gemini 4 Neon',
            model_effort: 'high',
            orchestrator_role: 'planner',
            fresh_input: 20_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
          {
            step_index: 4,
            ts_ms: t0 + 25_000,
            raw_model_id: 'Gemini Neon (Extra High)',
            model_id: 'gemini-4-neon',
            model_display: 'Gemini 4 Neon',
            model_effort: 'xhigh',
            orchestrator_role: 'planner',
            fresh_input: 21_000,
            cache_read: 0,
            visible_output: 300,
            thinking: 0,
          },
        ],
      });
      const steps = res.turns.flatMap((t) => t.steps);
      assert.equal(steps[0].model_effort, 'high');
      assert.equal(steps[0].orchestrator_role, 'planner');
      assert.equal(steps[1].model_effort, 'xhigh');
      assert.equal(steps[1].orchestrator_role, 'planner');
      assert.equal(steps[1].cache_event, 'effort_switch');
    },
  );

  // 3) DB-only fallback also treats aliases as same model -> effort_switch & preserves role
  const fbRes = analyzeSessionTranscript({
    sessionId: 'sess-neon-fb-effort',
    transcriptPath: join(tmpdir(), 'missing-neon-fb-effort.jsonl'),
    nowMs: t0 + 50_000,
    dbSteps: [
      {
        step_index: 2,
        ts_ms: t0 + 1_000,
        raw_model_id: 'Gemini 4 Neon (High)',
        model_id: 'Gemini 4 Neon (High)',
        orchestrator_role: 'executor',
        fresh_input: 20_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
      {
        step_index: 4,
        ts_ms: t0 + 20_000,
        raw_model_id: 'Gemini Neon (XHigh)',
        model_id: 'Gemini Neon (XHigh)',
        orchestrator_role: 'executor',
        fresh_input: 21_000,
        cache_read: 0,
        visible_output: 200,
        thinking: 0,
      },
    ],
  });
  assert.equal(fbRes.turns[0].steps[0].model_effort, 'high');
  assert.equal(fbRes.turns[0].steps[0].orchestrator_role, 'executor');
  assert.equal(fbRes.turns[1].steps[0].model_effort, 'xhigh');
  assert.equal(fbRes.turns[1].steps[0].orchestrator_role, 'executor');
  assert.equal(fbRes.turns[1].steps[0].cache_event, 'effort_switch');
});

