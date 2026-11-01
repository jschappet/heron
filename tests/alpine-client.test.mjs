import { test } from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';
const client = readFileSync(new URL('../alpine_custom.js', import.meta.url), 'utf8');
test('shared client encodes login, preserves cookies, and builds pagination', async () => {
  const requests = [];
  const context = vm.createContext({ URLSearchParams, console: { log() {} }, window: {},
    document: { addEventListener() {} }, localStorage: { getItem() { return null; } },
    fetch: async (url, options) => {
      requests.push({url, options});
      if (!options) return { ok: true, json: async () => [
        {key:'login',url:'/api/auth/login',method:'POST'},
        {key:'iot_enrollment_decide',url:'/api/iot/enrollments/{id}',method:'POST'},
        {key:'iot_device_metrics',url:'/api/iot/devices/{device_id}/metrics',method:'GET'}] };
      return {ok:true, headers: {get:()=> 'application/json'}, json:async()=>({})};
    }
  });
  vm.runInContext(client, context);
  await vm.runInContext("apiCall('login', {}, new URLSearchParams({username:'a+b',password:'p&='}))", context);
  assert.equal(requests[1].options.body, 'username=a%2Bb&password=p%26%3D');
  assert.equal(requests[1].options.credentials, 'same-origin');
  assert.equal(requests[1].options.headers['Content-Type'], 'application/x-www-form-urlencoded');
  await vm.runInContext("apiCall('iot_device_metrics', {device_id:'a/b',limit:500,before_id:7})", context);
  assert.equal(requests.at(-1).url, '/api/iot/devices/a%2Fb/metrics?limit=500&before_id=7');
  await vm.runInContext("apiCall('iot_enrollment_decide', {id:2}, {action:'approve'}, {headers:{'X-IoT-Admin':'1'}})", context);
  assert.equal(requests.at(-1).options.headers['X-IoT-Admin'], '1');
  assert.equal(requests.at(-1).options.body, '{"action":"approve"}');
});

test('capabilities refresh after login and logout and when a route becomes available', async () => {
 let signedIn=false, granted=false, capabilityLoads=0;
 const context=vm.createContext({URLSearchParams,window:{},console:{log(){}},document:{addEventListener(){}},localStorage:{getItem:()=>null},
 fetch:async(url,options)=>{
  if(!options) { capabilityLoads++; return {ok:true,json:async()=>[
   {key:'login',url:'/login',method:'POST'},{key:'logout',url:'/logout',method:'POST'},
   ...(signedIn&&granted?[{key:'pantry_read',url:'/pantry',method:'GET'}]:[])
  ]}; }
  if(url==='/login') signedIn=true;
  if(url==='/logout') signedIn=false;
  return {ok:true,headers:{get:()=> 'application/json'},json:async()=>({})};
 }});
 vm.runInContext(client,context);
 await vm.runInContext('loadRoutes()',context);
 await vm.runInContext("apiCall('login',{}, {})",context);
 granted=true;
 await vm.runInContext("apiCall('pantry_read')",context);
 assert.equal(capabilityLoads,2);
 await vm.runInContext("apiCall('logout')",context);
 await assert.rejects(vm.runInContext("apiCall('pantry_read')",context),/Unknown API function/);
 signedIn=true;
 await vm.runInContext("apiCall('pantry_read')",context);
});
