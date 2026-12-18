import { test } from 'node:test';
import assert from 'node:assert/strict';
import { smoke } from '../utils/smoke-heron.mjs';

const live = { HERON_SMOKE_URL: 'https://example.com' };
const fixture = {
  HERON_SMOKE_FIXTURE: '1', HERON_SMOKE_USER: 'smokemember',
  HERON_SMOKE_PASSWORD: 'test fixture only',
};
const json = (body, options) => Response.json(body, options);

test('read-only mode checks the build and ignores placeholder flags', async () => {
  const seen = [];
  const results = await smoke(live, async (url, request) => {
    seen.push([url.pathname, request.method || 'GET']);
    assert.equal(request.headers.has('cookie'), false);
    return url.pathname.endsWith('ONLINE')
      ? json({ build: 'test-build', status: { uploads: 'fail' } })
      : json({ authenticated: false });
  });
  assert.deepEqual(seen, [['/api/config/ONLINE', 'GET'], ['/api/profile', 'GET']]);
  assert.equal(results.filter(r => r.status === 'pass').length, 2);
  assert.equal(results.filter(r => r.status === 'skip').length, 6);
});

test('fixture mode refuses a remote origin without making a request', async () => {
  await assert.rejects(() => smoke({ ...fixture, ...live }, () => assert.fail()), /loopback/);
});

test('wrong build fails even when HTTP succeeds', async () => {
  const results = await smoke({ ...live, HERON_SMOKE_EXPECT_BUILD: 'wanted' },
    async url => json(url.pathname.endsWith('ONLINE') ? { build: 'old' } : { authenticated: false }));
  assert.equal(results[0].status, 'fail');
});

function fakeHeron({ corrupt = false } = {}) {
  let image, recipient, loggedIn = false;
  return async (url, req) => {
    switch (url.pathname) {
      case '/api/config/ONLINE': return json({ build: 'test-build' });
      case '/api/profile':
        return json(loggedIn && req.headers.get('cookie') === 'sid=fixture'
          ? { authenticated: true, user: { id: 123 } } : { authenticated: false });
      case '/api/auth/login':
        assert.equal(req.body.get('username'), 'smokemember');
        loggedIn = true;
        return json({}, { headers: { 'Set-Cookie': 'sid=fixture; Path=/' } });
      case '/api/drafts/list':
        assert.equal(req.headers.get('cookie'), 'sid=fixture');
        return json({ drafts: [] });
      case '/api/drafts/create': {
        assert.equal(req.headers.get('cookie'), 'sid=fixture');
        const { meta } = JSON.parse(req.body);
        assert.match(meta.experiment_id, /^raft-story-enter-/);
        assert.equal(meta.private_story_location.precision, 'nearby');
        assert.equal(meta.latitude, undefined);
        return json({ id: 41, status: 'draft' });
      }
      case '/api/drafts/41/submit':
        assert.equal(req.headers.get('cookie'), 'sid=fixture');
        return json({ id: 41, status: 'submitted' });
      case '/api/upload':
        assert.equal(req.headers.get('cookie'), 'sid=fixture');
        image = await req.body.get('file').arrayBuffer();
        return json({ url: '/demo.png' });
      case '/demo.png':
        assert.equal(req.headers.has('cookie'), false);
        return new Response(corrupt ? 'wrong content' : image);
      case '/api/auth/register':
        assert.equal(req.headers.has('cookie'), false);
        recipient = JSON.parse(req.body).email;
        return new Response('registered');
      case '/api/v1/messages':
        assert.equal(url.port, '8025');
        return json({ messages: [{ ID: 'fixture-message', To: [{ Address: recipient }] }] });
      case '/api/v1/message/fixture-message':
        return json({ Text: 'http://localhost:8080/api/auth/token/example' });
      case '/api/auth/logout':
        assert.equal(req.headers.get('cookie'), 'sid=fixture');
        loggedIn = false;
        return new Response('logged out');
      default: throw new Error('Unexpected URL');
    }
  };
}
test('fixture mode exercises all positive checks', async () => {
  const results = await smoke(fixture, fakeHeron());
  assert.equal(results.length, 8);
  assert.ok(results.every(r => r.status === 'pass'), JSON.stringify(results));
});

test('an HTTP 200 serving wrong image bytes fails the upload check', async () => {
  const results = await smoke(fixture, fakeHeron({ corrupt: true }));
  assert.equal(results.find(r => r.name.startsWith('image')).status, 'fail');
  assert.equal(results.find(r => r.name.startsWith('session logout')).status, 'pass');
});
