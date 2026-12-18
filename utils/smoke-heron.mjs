import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { CookieJar } from 'tough-cookie';

const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNQWBAAAAH0ARFrslX0AAAAAElFTkSuQmCC', 'base64');

function origin(raw, localOnly = false) {
  const url = new URL(raw);
  assert.ok(['http:', 'https:'].includes(url.protocol), 'Expected an HTTP(S) origin');
  assert.ok(!url.username && !url.password && url.pathname === '/' && !url.search && !url.hash,
    'Provide an origin without credentials or a path');
  if (localOnly) assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(url.hostname),
    'Fixture writes require loopback Heron and Mailpit origins');
  return url.origin;
}

export async function smoke(env, fetchImpl = fetch) {
  const fixture = env.HERON_SMOKE_FIXTURE === '1';
  const base = origin(env.HERON_SMOKE_URL || 'http://localhost:8080', fixture);
  const sink = fixture ? origin(env.HERON_SMOKE_MAILPIT_URL || 'http://localhost:8025', true) : null;
  if (fixture) assert.ok(env.HERON_SMOKE_USER && env.HERON_SMOKE_PASSWORD,
    'Fixture mode requires a seeded member via HERON_SMOKE_USER and HERON_SMOKE_PASSWORD');
  const cookies = new CookieJar();
  async function request(path, options = {}, { session = false, host = base } = {}) {
    const url = new URL(path, host);
    assert.equal(url.origin, host, 'Refusing a cross-origin request');
    const headers = new Headers(options.headers);
    if (session) {
      const cookie = await cookies.getCookieString(url.href);
      if (cookie) headers.set('Cookie', cookie);
    }
    const response = await fetchImpl(url, {
      ...options, headers, redirect: 'manual', signal: AbortSignal.timeout(5000),
    });
    if (session) for (const cookie of response.headers.getSetCookie()) {
      await cookies.setCookie(cookie, url.href);
    }
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return response;
  }

  const results = [];
  async function check(name, action, skip) {
    if (skip) { results.push({ name, status: 'skip', detail: skip }); return false; }
    try {
      const detail = await action();
      results.push({ name, status: 'pass', ...(detail ? { detail } : {}) });
      return true;
    } catch (error) {
      results.push({ name, status: 'fail', detail: error.message });
      return false;
    }
  }

  await check('deployment build', async () => {
    const build = (await (await request('/api/config/ONLINE')).json()).build;
    assert.ok(typeof build === 'string' && build.trim(), 'No build ID returned');
    if (env.HERON_SMOKE_EXPECT_BUILD) {
      assert.equal(build, env.HERON_SMOKE_EXPECT_BUILD, 'Unexpected build ID');
    }
    return build;
  });
  await check('signed-out session', async () => {
    const profile = await (await request('/api/profile')).json();
    assert.equal(profile.authenticated, false);
  });

  const fixtureOnly = fixture ? undefined : 'requires an isolated fixture instance';
  const loginOK = await check('database + authenticated session', async () => {
    await request('/api/auth/login', { method: 'POST', body: new URLSearchParams({
      username: env.HERON_SMOKE_USER, password: env.HERON_SMOKE_PASSWORD,
    }) }, { session: true });
    const { authenticated, user } = await (await request('/api/profile', {}, { session: true })).json();
    assert.equal(authenticated, true, 'Profile did not recognize the session');
    assert.ok(Number.isInteger(user?.id), 'No database-backed member profile returned');
  }, fixtureOnly);
  const memberOnly = fixtureOnly || (!loginOK ? 'member sign-in failed' : undefined);
  await check('private draft list', async () => {
    const response = await (await request('/api/drafts/list?mine=true', {}, { session: true })).json();
    assert.ok(Array.isArray(response.drafts), 'Expected a draft list');
  }, memberOnly);
  await check('story submission for map review', async () => {
    const run = randomBytes(8).toString('hex');
    const draft = await (await request('/api/drafts/create', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        doc_type: 'experiment', title: 'TEST ONLY: Heron smoke story ' + run,
        body_md: '', tags: '[]',
        meta: {
          journey_version: 1, experiment_id: 'raft-story-enter-smoke-' + run,
          experiment_status: 'completed', story_markdown: '# TEST ONLY\nSynthetic smoke fixture.',
          private_story_location: {
            kind: 'address', address: '2405 E College Way', city: 'Mount Vernon', state: 'WA', precision: 'nearby',
          },
        },
      }),
    }, { session: true })).json();
    assert.ok(Number.isSafeInteger(draft.id) && draft.id > 0, 'No story ID returned');
    const submitted = await (await request('/api/drafts/' + draft.id + '/submit',
      { method: 'POST' }, { session: true })).json();
    assert.equal(submitted.id, draft.id, 'A different story was submitted');
    assert.equal(submitted.status, 'submitted', 'Story did not enter review');
  }, memberOnly);
  await check('image upload + serving', async () => {
    const form = new FormData();
    form.append('file', new Blob([png], { type: 'image/png' }), 'heron-smoke.png');
    const { url } = await (await request('/api/upload', { method: 'POST', body: form }, { session: true })).json();
    assert.ok(typeof url === 'string' && url.length, 'Upload returned no URL');
    const file = await request(url);
    assert.deepEqual(Buffer.from(await file.arrayBuffer()), png, 'Served image differed from uploaded image');
  }, memberOnly);
  await check('registration + SMTP delivery', async () => {
    const username = 'smk' + randomBytes(5).toString('hex');
    const email = `${username}@heron-smoke.invalid`;
    await request('/api/auth/register', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ username, email }),
    });
    const until = Date.now() + 12000;
    do {
      const { messages } = await (await request('/api/v1/messages?limit=50', {}, { host: sink })).json();
      assert.ok(Array.isArray(messages), 'Mailpit did not return a message list');
      const delivered = messages.find(m => m.To?.some(a => a.Address === email));
      if (delivered) {
        const message = await (await request('/api/v1/message/' + encodeURIComponent(delivered.ID), {}, { host: sink })).json();
        assert.match(String(message.Text || '') + String(message.HTML || ''), /\/api\/auth\/token\//,
          'Registration arrived without a verification link');
        return;
      }
      if (Date.now() < until) await delay(500);
    } while (Date.now() < until);
    throw new Error('No registration message reached Mailpit');
  }, fixtureOnly);
  await check('session logout', async () => {
    await request('/api/auth/logout', { method: 'POST' }, { session: true });
    const profile = await (await request('/api/profile', {}, { session: true })).json();
    assert.equal(profile.authenticated, false, 'Profile still authenticated after logout');
  }, memberOnly);
  return results;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const results = await smoke(process.env);
    for (const { status, name, detail } of results) {
      console.log(`${status.toUpperCase()} ${name}${detail ? ': ' + detail : ''}`);
    }
    if (results.some(r => r.status === 'fail')) process.exitCode = 1;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
