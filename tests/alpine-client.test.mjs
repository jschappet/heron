import {test} from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import {createApiClient, ApiError, fillUrl, buildQuery, api as singleton} from '../shared/api/heron-client.mjs';
import {createCapabilityStore, api as svelteApi} from '../shared/api/svelte.mjs';
import {installAlpineClient} from './helpers/alpine-client.mjs';

const capability = (key, method='GET', url=`/api/${key}`, auth=false) => ({key,method,url,auth});
const json = (value, options) => Response.json(value, options);
const deferred = () => {let resolve, reject; const promise = new Promise((yes,no)=>{resolve=yes;reject=no;}); return {promise,resolve,reject};};

test('shared transport encodes forms, preserves cookies, builds pagination, and sends custom headers', async () => {
  const requests=[];
  const api=createApiClient({getToken:()=>null,fetch:async(url,options)=>{
    requests.push({url,options});
    if (url==='/api/config/capabilities') return json([
      capability('login','POST'),capability('decide','POST','/api/decide/{id}'),capability('metrics','GET','/api/devices/{device_id}/metrics')
    ]);
    return json({});
  }});
  await api.call('login',{},new URLSearchParams({username:'a+b',password:'p&='}));
  assert.equal(requests[1].options.body,'username=a%2Bb&password=p%26%3D');
  assert.equal(requests[1].options.credentials,'same-origin');
  assert.equal(requests[1].options.headers.get('Content-Type'),'application/x-www-form-urlencoded');
  await api.call('metrics',{device_id:'a/b',limit:500,before_id:7});
  assert.equal(requests.at(-1).url,'/api/devices/a%2Fb/metrics?limit=500&before_id=7');
  await api.call('decide',{id:2},{action:'approve'},{headers:{'X-IoT-Admin':'1','If-Match':'"revision-1"'}});
  assert.equal(requests.at(-1).options.headers.get('X-IoT-Admin'),'1');
  assert.equal(requests.at(-1).options.headers.get('If-Match'),'"revision-1"');
  assert.equal(requests.at(-1).options.body,'{"action":"approve"}');
});

test('capabilities refresh after login/logout and when a route becomes available', async () => {
  let signedIn=false,granted=false,loads=0;
  const api=createApiClient({fetch:async(url)=>{
    if(url==='/api/config/capabilities') {loads++;return json([
      capability('login','POST'),capability('logout','POST'),...(signedIn&&granted?[capability('pantry_read')]:[])
    ]);}
    if(url==='/api/login') signedIn=true;
    if(url==='/api/logout') signedIn=false;
    return json({});
  }});
  await api.loadRoutes(); await api.call('login',{},{}); granted=true;
  await api.call('pantry_read'); assert.equal(loads,2);
  await api.call('logout'); await assert.rejects(api.call('pantry_read'),/Unknown API function/);
  signedIn=true;await api.call('pantry_read');
});

test('Alpine adapter installs the same API object and preserves loadRoutes compatibility', async () => {
  const listeners={},stores={};
  const context=vm.createContext({URLSearchParams,window:{},console:{error(){}},document:{addEventListener:(name,callback)=>listeners[name]=callback},
    localStorage:{getItem:()=>null},Alpine:{store:(name,value)=>stores[name]=value,effect(){}},
    fetch:async url=>url==='/api/config/capabilities'?json([capability('profile_json')]):json({user:{id:7}})});
  const api=installAlpineClient(context);
  listeners['alpine:init']();
  assert.equal(stores.api,api);
  assert.equal(context.window.loadRoutes,api.loadRoutes);
  assert.deepEqual(await stores.api.call('profile_json'),{user:{id:7}});
});

test('Svelte store shares the API instance and reacts to auth capability changes', async () => {
  assert.equal(svelteApi,singleton);
  let signedIn=false;
  const api=createApiClient({fetch:async url=>url==='/api/config/capabilities'?json([
    capability('login','POST'),...(signedIn?[capability('content_get')]:[])
  ]):(signedIn=true,json({}))});
  const store=createCapabilityStore(api),states=[];
  const unsubscribe=store.subscribe(routes=>states.push(routes?Object.keys(routes):null));
  assert.deepEqual(states,[null]);
  await store.load();assert.equal(await api.has('content_get'),false);
  await api.call('login',{},{});assert.equal(states.at(-1),null);
  await store.load();assert.equal(await api.has('content_get'),true);
  unsubscribe();const count=states.length;await store.refresh();assert.equal(states.length,count);
});

test('parallel initial calls share discovery; independent clients do not share permissions', async () => {
  const waiting=deferred();let loads=0;
  const api=createApiClient({fetch:async url=>{
    if(url==='/api/config/capabilities'){loads++;await waiting.promise;return json([capability('read')]);}
    return json({ok:true});
  }});
  const a=api.call('read'),b=api.call('read');waiting.resolve();await Promise.all([a,b]);assert.equal(loads,1);
  const other=createApiClient({fetch:async()=>json([])});
  assert.equal(await other.has('read'),false);assert.equal(await api.has('read'),true);
});

test('a capabilities response begun before invalidation cannot reinstate old privileges', async () => {
  const waiting=deferred();let loads=0;
  const api=createApiClient({fetch:async()=>{
    loads++;
    if(loads===1) {await waiting.promise;return json([capability('old_admin')]);}
    return json([capability('creator')]);
  }});
  const old=api.loadRoutes();api.invalidateCapabilities();waiting.resolve();
  assert.deepEqual(Object.keys(await old),['creator']);
  assert.equal(await api.has('old_admin'),false);assert.equal(loads,2);
});

test('failed discovery can be retried and inherited names are not capabilities', async () => {
  let loads=0;
  const api=createApiClient({fetch:async()=>++loads===1?new Response('Unavailable',{status:503}):json([])});
  await assert.rejects(api.loadRoutes(),error=>error instanceof ApiError&&error.status===503);
  assert.equal(await api.has('toString'),false);
  await assert.rejects(api.call('toString'),/Unknown API function/);
});

test('bearer discovery and calls use the configured transport, origin, and credentials', async () => {
  const requests=[];
  const api=createApiClient({baseUrl:'https://members.example.org/',credentials:'include',getToken:()=> 'token',fetch:async(url,options)=>{
    requests.push({url,options});return url.endsWith('/capabilities')?json([capability('read','GET','/api/read',true)]):json({});
  }});
  await api.call('read');
  assert.equal(requests[0].url,'https://members.example.org/api/config/capabilities');
  for(const {options} of requests) {
    assert.equal(options.headers.get('Authorization'),'Bearer token');assert.equal(options.credentials,'include');assert.equal(options.cache,'no-store');
  }
});

test('uploads use multipart, falsy JSON bodies survive, and abort signals pass through', async () => {
  const requests=[];
  const api=createApiClient({fetch:async(url,options)=>{
    if(url.endsWith('/capabilities'))return json([capability('save','POST')]);
    requests.push(options);if(options.signal?.aborted)throw options.signal.reason;
    return json({});
  }});
  const form=new FormData();form.append('name','Photo');
  await api.call('save',{},form,{headers:{'content-type':'application/json'}});
  assert.equal(requests[0].body,form);assert.equal(requests[0].headers.has('Content-Type'),false);
  await api.call('save',{},false);assert.equal(requests[1].body,'false');
  const controller=new AbortController();controller.abort();
  await assert.rejects(api.call('save',{},null,{signal:controller.signal}),error=>error.name==='AbortError');
  assert.equal(requests.at(-1).signal,controller.signal);
});

test('structured errors preserve conflict details, status, and the original response', async () => {
  const response=json({message:'Draft changed',revision_id:'new'},{status:409});
  const api=createApiClient({fetch:async url=>url.endsWith('/capabilities')?json([capability('save','POST')]):response});
  await assert.rejects(api.call('save',{},{}),error=>{
    assert.ok(error instanceof ApiError);assert.equal(error.status,409);assert.equal(error.capability,'save');
    assert.equal(error.data.revision_id,'new');assert.equal(error.response,response);assert.match(error.message,/Draft changed/);return true;
  });
});

test('JSON, Markdown, binary downloads, raw responses, and empty responses are supported', async () => {
  const api=createApiClient({fetch:async url=>{
    if(url.endsWith('/capabilities'))return json([capability('archive'),capability('empty'),capability('problem')]);
    if(url==='/api/empty')return new Response(null,{status:204});
    if(url==='/api/problem')return new Response('{"result":true}',{headers:{'Content-Type':'application/problem+json'}});
    return new Response('Markdown contents',{headers:{'Content-Type':'text/markdown','Content-Disposition':'attachment; filename="experiment.md"'}});
  }});
  assert.equal(await api.call('archive'),'Markdown contents');
  const blob=await api.call('archive',{},null,{responseType:'blob'});assert.equal(await blob.text(),'Markdown contents');
  const buffer=await api.call('archive',{},null,{responseType:'arrayBuffer'});assert.equal(new TextDecoder().decode(buffer),'Markdown contents');
  const response=await api.call('archive',{},null,{responseType:'response'});assert.match(response.headers.get('Content-Disposition'),/experiment.md/);
  assert.equal(await api.call('empty'),null);assert.deepEqual(await api.call('problem'),{result:true});
});

test('path parameters reject missing values and query parameters retain false and zero',()=>{
  assert.equal(fillUrl('/api/{id}',{id:'a/b'}),'/api/a%2Fb');assert.throws(()=>fillUrl('/api/{id}',{}),/Missing param/);
  assert.throws(()=>fillUrl('/api/{id}',{id:undefined}),/Missing param/);
  assert.equal(buildQuery({zero:0,no:false,empty:'',missing:null}),'zero=0&no=false');
});
