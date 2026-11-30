// Run with xvfb-run and a private CORTEX_COMMAND_TMPDIR. No Cortex process,
// archive, credentials, API or paid-capable Start is used by this fixture.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createHash } from 'node:crypto';
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';
import { observeDirectAnswer, readDirectAnswer } from './qualify-dev-terminal.mjs';

const { DISPLAY, XAUTHORITY, CORTEX_COMMAND_TMPDIR } = process.env;
assert(/^:\d+$/.test(DISPLAY ?? '') && XAUTHORITY && CORTEX_COMMAND_TMPDIR,
  'run under private xvfb-run and Cortex command scratch');
const cmd = (program, argv, options) =>
  execFileSync(program, argv, { timeout: 8000, ...options });
cmd('xdpyinfo', []);
assert.throws(() => execFileSync('xdpyinfo', [], {
  env: { ...process.env, XAUTHORITY: '/dev/null' }, stdio: 'ignore', timeout: 3000,
}), 'private Xvfb accepted an unauthenticated client');

const scratch = realpathSync(CORTEX_COMMAND_TMPDIR);
assert.equal(statSync(scratch).mode & 0o077, 0, 'scratch directory is not private');
const evidence = join(scratch, 'fixture-images');
mkdirSync(evidence, { mode: 0o700 });
const schema = readFileSync(new URL('../crates/cortex-core/src/store/schema.sql', import.meta.url), 'utf8');
const expected = { projectId: 'fixture-project', taskId: 'fixture-draft', answer: 'Fixture revision-zero answer' };
const completed = `
  BEGIN;
  UPDATE workspace_tasks SET execution_id='execution';
  INSERT INTO workspace_starts VALUES ('execution','fixture-draft','fixture-project','owner','request','native-desktop','source','claimed',1,'now');
  INSERT INTO workspace_executions VALUES ('execution','fixture-draft','runtime','session',1,1,'now');
  INSERT INTO runtime_tasks(task_id,state,revision,goal,synthesis,created_at,updated_at)
    VALUES ('runtime','COMPLETED',0,'no-paid fixture','Fixture revision-zero answer','now','now');
  INSERT INTO acp_host_sessions VALUES ('session','/fixture','runtime','{"name":"cortex-native"}','{}','[]','now',NULL);
  INSERT INTO trusted_channels(channel_id,secret_hash,task_id,principal_thread_id,role,attempt_id,owner_epoch,issued_at,revoked_at)
    VALUES ('channel','fixture-only','runtime','thread','coordinator','attempt',1,'now','now');
  INSERT INTO delegation_provisioning(idempotency_key,task_id,attempt_id,role_id,step,status,channel_id,engine_session_ref,owner_epoch,created_at,updated_at)
    VALUES ('provision','runtime','attempt','orchestrator','ready','terminated','channel','child-session',1,'now','now');
  INSERT INTO runtime_events(task_id,type,actor,payload_json,created_at) VALUES
    ('runtime','ANSWER_SUBMITTED','runtime','{"text":"Fixture revision-zero answer","strategy":{"ground":"informational"},"actor":"channel"}','now'),
    ('runtime','NATIVE_TURN_SETTLED','fixture','{"channel_id":"channel","stop_reason":"end_turn","usage_id":"usage"}','now');
  INSERT INTO usage_records(id,task_id,attempt_id,engine_session_ref,call_sequence,basis,stop_reason,created_at)
    VALUES ('usage','runtime','attempt','native:attempt:child-session',1,'observed','end_turn','now');
  COMMIT;
`;
const windows = new Set();
function show(name, body, button) {
  const child = spawn('xmessage', ['-geometry', '480x150+5+5', '-title', name,
    '-buttons', button, body], { stdio: 'inherit' });
  const done = once(child, 'close');
  windows.add({ child, done });
  return done;
}
function findWindow(title) {
  // Titles contain only fixture constants and are searched as anchored names.
  try {
    const ids = cmd('xdotool', ['search', '--onlyvisible', '--name', '^' + title + '$'],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim().split('\n');
    assert.equal(ids.length, 1, 'fixture window is ambiguous');
    return ids[0];
  } catch (error) {
    if (error.status === 1 && !error.stdout && !error.stderr) return null;
    throw error;
  }
}
async function waitWindow(title) {
  for (let i = 0; i < 40; i++) {
    const id = findWindow(title);
    if (id) return id;
    await delay(50);
  }
  assert.fail('fixture window did not become visible');
}
function capture(caseName, kind) {
  const destination = join(evidence, caseName + '-' + kind + '.png');
  cmd('ffmpeg', ['-nostdin', '-v', 'error', '-n', '-f', 'x11grab', '-i', DISPLAY,
    '-frames:v', '1', '-threads', '1', '-update', '1', destination]);
  cmd('ffmpeg', ['-nostdin', '-v', 'error', '-i', destination, '-frames:v', '1', '-f', 'null', '-']);
  const image = readFileSync(destination);
  assert.equal(image.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
  assert(image.length > 1000);
  return createHash('sha256').update(image).digest('hex');
}

// Compare the actual answer area against a separately rendered known-answer
// reference in the same private display/font configuration. xmessage has no
// title decoration here; the crop deliberately excludes the button.
function answerPixels() {
  return cmd('ffmpeg', ['-nostdin', '-v', 'error', '-f', 'x11grab', '-video_size', '460x85',
    '-i', DISPLAY + '+12,12', '-frames:v', '1', '-threads', '1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']);
}

async function run(label, { mutate = '', displayFinal = true, body = expected.answer,
  failure, changeOnCapture = false } = {}) {
  const path = join(scratch, label + '.sqlite3');
  const db = new DatabaseSync(path);
  const before = 'Fixture ' + label + ' draft';
  const final = 'Fixture ' + label + ' final revision zero';
  const captures = [];
  try {
    db.exec(schema);
    db.exec("INSERT INTO workspace_projects VALUES ('fixture-project','/fixture','owner','now',1), ('other-project','/other','owner','now',1)");
    db.exec("INSERT INTO tasks VALUES ('runtime','/fixture','now')");
    db.exec("INSERT INTO workspace_tasks(task_id,project_id,description,created_at) VALUES ('fixture-draft','fixture-project','no-paid fixture','now')");
    const clicked = show(before, before, 'Complete fixture:42');
    const win = await waitWindow(before);
    assert.equal(readDirectAnswer(path, expected), null, 'pre-Start draft must stay pending');
    assert.equal(findWindow(final), null, 'final fixture rendered before input');
    const pre = capture(label, 'pre-input');
    if (label === 'exact') {
      await assert.rejects(observeDirectAnswer({
        path, expected, rendered: () => Boolean(findWindow(final)),
        capture: kind => {
          assert.equal(kind, 'diagnostic');
          return capture(label, 'pre-input-diagnostic');
        },
        timeoutMs: 100, pollMs: 20,
      }), /missing durable final answer/);
      console.log('PASS no-paid fixture: pre-start remained incomplete');
    }
    // xmessage sets a focused default button only with -default; click its
    // actual bottom-left button instead of triggering fixture code directly.
    cmd('xdotool', ['mousemove', '--window', win, '52', '132', 'click', '1']);
    assert.deepEqual(await Promise.race([clicked, delay(2500, ['input-timeout'], { ref: false })]), [42, null],
      'fixture did not receive XTEST button input');

    db.exec(completed + mutate);
    let shown;
    if (displayFinal) {
      shown = show(final, body, 'Close fixture:0');
      await waitWindow(final);
    } else {
      shown = show(before, 'Fixture pending screen', 'Close fixture:0');
      await waitWindow(before);
    }
    const observe = observeDirectAnswer({
      path, expected, rendered: () => Boolean(findWindow(final)) && answerPixels().equals(reference),
      capture: kind => {
        captures.push(kind);
        const digest = capture(label, kind);
        if (changeOnCapture && kind === 'terminal') db.exec("UPDATE runtime_tasks SET synthesis='changed after capture'");
        assert.notEqual(digest, pre, 'post-input screen matches the pre-input screen');
        console.log('Fixture-only ' + label + ' ' + kind + ' PNG SHA-256: ' + digest);
        return digest;
      },
      timeoutMs: 500, pollMs: 30,
    });
    if (failure) {
      await assert.rejects(observe, failure);
      assert.deepEqual(captures, changeOnCapture ? ['terminal'] : ['diagnostic']);
    } else {
      const result = await observe;
      assert.deepEqual(captures, ['terminal']);
      assert.equal(result.state, 'COMPLETED');
      assert.equal(result.revision, 0);
      assert.equal(result.startState, 'claimed');
      assert.equal(result.execution, 'execution');
      assert.match(result.postScreenshotSha256, /^[a-f0-9]{64}$/);
    }
    const renderedChild = [...windows].find(x => x.done === shown);
    renderedChild.child.kill();
    await shown;
    console.log('PASS no-paid fixture: ' + label);
  } finally {
    db.close();
  }
}

let reference;
try {
  const referenceWindow = show('Fixture known answer reference', expected.answer, 'Close fixture:0');
  await waitWindow('Fixture known answer reference');
  reference = answerPixels();
  assert.equal(reference.length, 460 * 85 * 3);
  [...windows].find(x => x.done === referenceWindow).child.kill();
  await referenceWindow;
  await run('exact');
  await run('missing-start', { mutate: 'DELETE FROM workspace_starts', failure: /missing native Start identity/ });
  await run('wrong-start', { mutate: "UPDATE workspace_starts SET project_id='other-project'", failure: /wrong or missing native Start identity/ });
  await run('wrong-state', { mutate: "UPDATE workspace_starts SET state='unknown'", failure: /admission state/ });
  await run('missing-display-session', { mutate: 'DELETE FROM acp_host_sessions', failure: /display session/ });
  await run('wrong-display-project', { mutate: "UPDATE acp_host_sessions SET project_root='/other'", failure: /display session/ });
  await run('missing-channel', { mutate: 'DELETE FROM trusted_channels', failure: /native channel/ });
  await run('wrong-channel-task', {
    mutate: "INSERT INTO tasks VALUES ('another-runtime','/other','now'); UPDATE trusted_channels SET task_id='another-runtime'",
    failure: /native channel/,
  });
  await run('wrong-channel-epoch', { mutate: 'UPDATE trusted_channels SET owner_epoch=2', failure: /native channel/ });
  await run('missing-answer-actor', {
    mutate: "UPDATE runtime_events SET payload_json=json_remove(payload_json,'$.actor') WHERE type='ANSWER_SUBMITTED'",
    failure: /direct answer actor/,
  });
  await run('wrong-answer-actor', {
    mutate: "UPDATE runtime_events SET payload_json=json_set(payload_json,'$.actor','other-channel') WHERE type='ANSWER_SUBMITTED'",
    failure: /direct answer actor/,
  });
  await run('missing-child-session', { mutate: 'DELETE FROM delegation_provisioning', failure: /native engine session/ });
  await run('wrong-child-session', { mutate: "UPDATE delegation_provisioning SET engine_session_ref='unrelated-child'", failure: /native engine session/ });
  await run('wrong-final-body', { body: 'Fixture stale answer', failure: /missing rendered final answer/ });
  await run('missing-final', { displayFinal: false, failure: /missing rendered final answer/ });
  await run('unstable-terminal', { changeOnCapture: true, failure: /no exact revision-zero direct answer/ });
} finally {
  for (const { child } of windows) {
    if (child.exitCode === null && child.signalCode === null) child.kill();
  }
  await Promise.allSettled([...windows].map(x => x.done));
}
