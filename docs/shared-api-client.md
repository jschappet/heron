# Shared capabilities-driven API client

`shared/api/` is a dependency-free ES module package named `@heron/api-client`.
Alpine and the member workspace use the same transport; endpoint discovery stays
in Heron's capabilities API. There is no DOM, Alpine, or Svelte dependency in the
core module, and importing it performs no requests.

## Existing Alpine interface

The interface is unchanged:

```js
await Alpine.store('api').call('content_get', {id});
await Alpine.store('api').refreshCapabilities();
```

`alpine_custom.js` imports the shared singleton and installs it as the Alpine API
store. Existing member/profile/auth stores remain in that adapter. Its
`window.loadRoutes` compatibility helper is retained.

The adapter imports `./heron-client.mjs`. Heron serves the dependency alongside
its adapter at `/api/config/heron-client.mjs`. The admin synchronizer also copies
it alongside `/assets/js/alpine_custom.js` into both sites and includes it in the
integrity manifest. Deploy the adapter and dependency together.

## Svelte usage

Add the local package as a file dependency in the future member application, or
import its source through the application's workspace setup. The package includes
TypeScript declarations and requires no framework dependencies.

```svelte
<script>
  import {onMount} from 'svelte';
  import {api, capabilities} from '@heron/api-client/svelte';

  let error = '';
  onMount(() => {
    void capabilities.load().catch(cause => { error = cause.message; });
  });

  async function openDraft(id) {
    return api.call('content_get', {id});
  }
</script>

{#if error}<p role="alert">{error}</p>{/if}
{#if $capabilities?.content_create}<button>Create a draft</button>{/if}
```

The adapter implements Svelte's store contract without importing Svelte. It
subscribes to the shared client's capabilities; it does not maintain another
route cache or implement another fetch wrapper. `null` means capabilities are
unknown or invalidated. Subscription alone does not trigger a request. Use
`capabilities.load()` on mount, or `refresh()` when grants change. Capability
availability is UI guidance, never a replacement for server authorization.

Successful login/logout invalidates capabilities and notifies subscribers.
The next named call reloads them. After a login that does not navigate or load
profile data, explicitly await `capabilities.load()` to update controls.

## Named calls and response modes

```js
import {api, ApiError} from '@heron/api-client';

await api.call('content_update', {id}, payload, {
  headers: {'If-Match': `"${revisionId}"`},
  signal: controller.signal,
});

const markdown = await api.call('content_work_markdown', {id});
const blob = await api.call('content_work_markdown', {id}, null, {
  responseType: 'blob',
});
const response = await api.call('content_work_markdown', {id}, null, {
  responseType: 'response',
});
```

Modes are `auto` (default), `json`, `text`, `blob`, `arrayBuffer`, and `response`.
Automatic mode recognizes JSON, including `+json` media types, and otherwise
returns text. Empty 204/205 and HEAD responses return null, except raw response
mode, which always returns the Response. Raw mode exposes headers such as ETag
and Content-Disposition. This supports binary exports without implying that a
full experiment-archive endpoint has already been implemented.

URLSearchParams uses URL-encoded bodies; FormData preserves multipart upload
boundaries. JSON bodies include false, zero, and empty strings. Path values are
encoded; consumed path parameters are excluded from GET/HEAD query strings.
Custom headers and cancellation signals pass through.

HTTP failures throw `ApiError`, with `status`, `capability`, `body`, parsed `data`,
and the original `response`. Network/abort failures retain their native errors.
No mutation is automatically retried. Components can handle HTTP 409 as a draft
conflict while preserving local edits.

## Client isolation and configuration

```js
import {createApiClient} from '@heron/api-client';

const client = createApiClient({
  baseUrl: 'https://my.example.org/',
  capabilitiesUrl: '/api/config/capabilities',
  fetch: customFetch,
  credentials: 'same-origin',
  getToken: () => token,
});
```

All options are optional. Defaults use the current origin, browser fetch, and the
existing `auth_token` localStorage key when accessible. Cookie credentials and
no-store caching apply to discovery and requests. A bearer token, when present,
also authenticates discovery so the route list matches the caller's identity.
Cross-origin cookies require an explicitly appropriate credentials option and
matching server policy; the initial member app is intended to use same-origin
API routing.

Concurrent initial calls share discovery. Unknown capabilities cause one refresh
attempt. Login/logout invalidation prevents an older in-flight capabilities
response from restoring stale permissions. Failed discovery can be retried.
Clients are isolated: use a fresh factory instance for each server request or
account, with an explicitly scoped transport/credentials source. Do not share the
browser singleton across server users. Invalidate explicitly on account changes
outside the named login/logout operations.
