import vm from 'node:vm';
import {readFileSync} from 'node:fs';
import {createApiClient} from '../../shared/api/heron-client.mjs';

// Exercise the real Alpine adapter with the real shared transport. Injecting the
// import bindings lets the existing VM fixtures run without experimental Node flags.
export function installAlpineClient(context) {
  const source = readFileSync(new URL('../../alpine_custom.js', import.meta.url), 'utf8');
  const importLine = "import { api, apiCall, loadRoutes } from './heron-client.mjs';\n";
  if (!source.startsWith(importLine)) throw new Error('Unexpected Alpine client import');
  context.api = createApiClient({fetch:context.fetch, getToken:() => context.localStorage?.getItem('auth_token')});
  context.apiCall = context.api.call;
  context.loadRoutes = context.api.loadRoutes;
  vm.runInContext(source.slice(importLine.length), context);
  return context.api;
}
