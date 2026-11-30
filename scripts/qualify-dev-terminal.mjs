// Post-Start observer only. Import from a foreground driver after its private
// launcher, archive/route, pre-Start journal and single XTEST input checks.
// This module cannot start a task and does not mint qualification evidence.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';

const present = value => typeof value === 'string' && value.trim().length !== 0;

export function readDirectAnswer(path, { projectId, taskId, answer }) {
  assert([projectId, taskId, answer].every(present), 'missing expected task identity or answer');
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    db.exec('PRAGMA query_only=1; BEGIN');
    const one = (sql, ...args) => db.prepare(sql).get(...args);
    const all = (sql, ...args) => db.prepare(sql).all(...args);
    const count = (sql, ...args) => one(sql, ...args).n;

    const draft = one(`SELECT t.project_id, t.execution_id, p.project_root
      FROM workspace_tasks t JOIN workspace_projects p USING(project_id) WHERE t.task_id=?`, taskId);
    assert(draft?.project_id === projectId && count('SELECT count(*) n FROM workspace_tasks') === 1,
      'wrong or missing fixture draft identity');
    const starts = all('SELECT execution_id, project_id, source_origin, state FROM workspace_starts WHERE task_id=?', taskId);
    if (draft.execution_id === null) {
      assert(starts.length === 0 && count('SELECT count(*) n FROM runtime_tasks') === 0,
        'task activity without a bound Start');
      return null;
    }
    assert(present(draft.execution_id) && starts.length === 1 && starts[0].execution_id === draft.execution_id
      && starts[0].project_id === projectId && starts[0].source_origin === 'native-desktop',
    'wrong or missing native Start identity');
    // Native desktop admits the direct call as claimed. Completion is proved
    // independently below, not inferred from this admission state.
    assert(starts[0].state === 'claimed', 'unexpected native Start admission state');
    const binding = one('SELECT runtime_task_id, acp_session_id, owner_epoch FROM workspace_executions WHERE execution_id=? AND task_id=?',
      draft.execution_id, taskId);
    assert([binding?.runtime_task_id, binding?.acp_session_id].every(present),
      'wrong or missing execution binding');
    const id = binding.runtime_task_id;
    const task = one('SELECT state, revision, synthesis FROM runtime_tasks WHERE task_id=?', id);
    assert(task && count('SELECT count(*) n FROM runtime_tasks') === 1, 'wrong or missing runtime task identity');
    const questions = count('SELECT count(*) n FROM pending_questions WHERE task_id=?', id);
    const questionEvents = count("SELECT count(*) n FROM runtime_events WHERE task_id=? AND type='USER_QUESTION_REQUESTED'", id);
    assert(questions === 0 && questionEvents === 0, 'unexpected owner question');
    assert(!['FAILED', 'CANCELLED', 'ABANDONED', 'NEEDS_YOU'].includes(task.state), 'failed or blocked runtime task');
    if (task.state !== 'COMPLETED') return null;

    // The logical desktop session is distinct from the ACP child session.
    const display = one(`SELECT s.project_root FROM acp_host_sessions s JOIN tasks t ON t.id=s.task_id
      WHERE s.session_id=? AND s.task_id=? AND s.project_root=t.project_root
        AND json_extract(s.client_info,'$.name')='cortex-native'`, binding.acp_session_id, id);
    assert(present(display?.project_root) && display.project_root === draft.project_root,
      'wrong or missing native display session');

    const direct = all("SELECT id, json_extract(payload_json,'$.text') text, json_extract(payload_json,'$.strategy.ground') ground, json_extract(payload_json,'$.actor') actor FROM runtime_events WHERE task_id=? AND type='ANSWER_SUBMITTED'", id);
    assert(task.revision === 0 && task.synthesis?.trim() === answer && direct.length === 1
      && direct[0].text?.trim() === answer && direct[0].ground === 'informational', 'no exact revision-zero direct answer');
    assert(count('SELECT count(*) n FROM runtime_nodes WHERE task_id=?', id) === 0, 'delegated execution');
    const replies = all("SELECT id, json_extract(payload_json,'$.channel_id') channel, json_extract(payload_json,'$.stop_reason') stop, json_extract(payload_json,'$.usage_id') usage FROM runtime_events WHERE task_id=? AND type='NATIVE_TURN_SETTLED'", id);
    const usage = all('SELECT id, attempt_id, engine_session_ref, call_sequence, failed, stop_reason FROM usage_records WHERE task_id=?', id);
    assert(replies.length === 1 && present(replies[0].channel) && replies[0].stop === 'end_turn'
      && usage.length === 1 && usage[0].id === replies[0].usage && present(usage[0].engine_session_ref)
      && usage[0].failed === 0 && usage[0].stop_reason === replies[0].stop,
    'missing or mismatched terminal reply and usage');
    // Completion can revoke the channel before the reply is settled. Require
    // retained identity, not a channel that is still authorized for calls.
    const channel = one(`SELECT attempt_id FROM trusted_channels
      WHERE channel_id=? AND task_id=? AND role='coordinator' AND owner_epoch=?`,
    replies[0].channel, id, binding.owner_epoch);
    assert(present(channel?.attempt_id) && channel.attempt_id === usage[0].attempt_id,
      'wrong or missing settled native channel');
    assert(direct[0].actor === replies[0].channel, 'direct answer actor does not match the settled native channel');
    const children = all(`SELECT engine_session_ref FROM delegation_provisioning
      WHERE channel_id=? AND task_id=? AND attempt_id=? AND role_id='orchestrator' AND owner_epoch=?`,
    replies[0].channel, id, channel.attempt_id, binding.owner_epoch);
    const child = children[0]?.engine_session_ref;
    assert(children.length === 1 && present(child) && child !== binding.acp_session_id
      && usage[0].engine_session_ref === `native:${channel.attempt_id}:${child}`,
    'wrong or missing settled native engine session');
    return {
      projectId, taskId, execution: draft.execution_id, runtimeTask: id, acpSession: binding.acp_session_id,
      state: task.state, revision: task.revision, starts: starts.length, startState: starts[0].state,
      questions, questionEvents, reply: replies[0], answerEvent: direct[0].id, ownerEpoch: binding.owner_epoch,
      answerSha256: createHash('sha256').update(answer).digest('hex'), usage: usage[0],
    };
  } finally {
    db.close();
  }
}

// rendered() must check the exact answer in the exact selected draft/window,
// not just any matching text. capture(kind) writes an exclusive, validated
// image and returns its SHA-256. A candidate frame alone is never a pass.
export async function observeDirectAnswer({ path, expected, rendered, capture, timeoutMs = 160_000, pollMs = 400 }) {
  const deadline = performance.now() + timeoutMs;
  let sawDurable = false;
  let capturedFrame = false;
  try {
    while (performance.now() < deadline) {
      const visible = await rendered() === true;
      const result = readDirectAnswer(path, expected);
      sawDurable ||= result !== null;
      if (result && visible) {
        const postScreenshotSha256 = await capture('terminal');
        assert(/^[a-f0-9]{64}$/.test(postScreenshotSha256 ?? ''), 'missing terminal screenshot digest');
        capturedFrame = true;
        assert.equal(await rendered(), true, 'rendered final answer changed during capture');
        assert.deepEqual(readDirectAnswer(path, expected), result, 'terminal task evidence changed during capture');
        return { ...result, postScreenshotSha256 };
      }
      await delay(Math.min(pollMs, Math.max(0, deadline - performance.now())));
    }
    throw new Error(sawDurable ? 'missing rendered final answer' : 'missing durable final answer');
  } catch (error) {
    if (!capturedFrame) {
      try {
        await capture('diagnostic');
      } catch (captureError) {
        throw new AggregateError([error, captureError], 'terminal observation and diagnostic capture failed');
      }
    }
    throw error;
  }
}
