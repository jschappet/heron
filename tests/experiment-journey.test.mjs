import {test} from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import {readFileSync} from 'node:fs';
const source = readFileSync(new URL('../shared/admin/js/experiment-journey.js',import.meta.url),'utf8');
function journey(call, search = '') {
  const context = vm.createContext({URL, URLSearchParams, crypto:{randomUUID:()=> 'test-id'},
    location:{search,href:'https://site.test/my/experiment/'}, history:{replaceState(){}},
    window:{addEventListener(){},removeEventListener(){}}, requireContentLogin:async()=>true,
    Alpine:{store:()=>({call})}});
  vm.runInContext(source,context);
  const form=vm.runInContext('experimentJourney()',context);
  form.$nextTick=async callback=>callback?.(); form.$refs={};
  return form;
}
function service(calls, failure) {
  return async (key,params,payload)=>{
    calls.push({key,params,payload});
    if (failure?.(key)) throw new Error('Unavailable');
    if (key==='profile_json') return {user:{id:7,display_name:'Garden Friend'}};
    if (key==='content_submit') return {id:42,doc_type:'experiment',status:'submitted',meta:{journey_version:1}};
    return payload ? {...payload,id:42,status:'draft',submitted_by:7} : {version:1};
  };
}
test('private workspace saves separately, resumes at next step, and never enters public metadata',async()=>{
  const calls=[];const form=journey(service(calls)); await form.init();
  form.work={interest:'Food',brain_dump:'SECRET',chosen_piece:'Visit farms',week_one_notes:'SECRET notes'};
  form.step=3;await form.next();
  assert.equal(form.step,4);assert.equal(form.id,42);assert.equal(form.dirty,false);
  const saved=calls.find(c=>c.key==='content_create').payload;
  assert.equal(JSON.parse(saved.details).step,4);assert.ok(JSON.parse(saved.details).start_date);
  assert.equal(JSON.stringify(saved.meta).includes('SECRET'),false);
  form.step=6;await form.next();assert.equal(form.doc.meta.story_exploration,'Food\n\nVisit farms');
  form.doc.meta.story_exploration='My own introduction';form.step=6;await form.next();
  assert.equal(form.doc.meta.story_exploration,'My own introduction');
});
test('save failure retains edits and does not advance or submit',async()=>{
  const calls=[];const form=journey(service(calls,key=>key==='content_create'));await form.init();
  form.work.brain_dump='Keep me';await form.next();
  assert.equal(form.step,1);assert.equal(form.work.brain_dump,'Keep me');assert.equal(form.id,null);
  assert.equal(calls.some(c=>c.key==='content_submit'),false);
});
test('submission requires the story, saves first, retains failed submission, and prevents duplicates',async()=>{
  const calls=[];let fail=true;const form=journey(service(calls,key=>key==='content_submit'&&fail));await form.init();
  form.step=8;await form.submit();assert.equal(form.step,7);assert.equal(calls.some(c=>c.key==='content_create'),false);
  form.doc.title='A new direction';Object.assign(form.doc.meta,{story_exploration:'Food',story_happened:'Could not visit',story_takeaway:'Call first',location:'Town',latitude:48,longitude:-122});
  form.step=8;await form.submit();assert.equal(form.id,42);assert.equal(form.editable,true);
  fail=false;await form.submit();assert.equal(form.editable,false);
  assert.equal(calls.filter(c=>c.key==='content_create').length,1);
  const count=calls.length;await form.submit();assert.equal(calls.length,count);
});
test('older backend fails closed before a private notebook can be created',async()=>{
  const calls=[];const form=journey(service(calls,key=>key==='experiment_workspace_ready'));await form.init();
  assert.equal(form.ready,false);assert.equal(await form.save(),false);
});
test('reopening restores owner notes, reviewers only see the story',async()=>{
  const saved={id:42,doc_type:'experiment',title:'Story',status:'draft',submitted_by:7,details:JSON.stringify({step:5,brain_dump:'SECRET'}),meta:{journey_version:1}};
  for (const owner of [true,false]) {
    const form=journey(async key=>key==='profile_json'?{user:{id:owner?7:8}}:key==='content_get'?{...saved,details:owner?saved.details:null}:{version:1}, '?id=42');
    await form.init();
    assert.equal(form.step,owner?5:8);
    assert.equal(form.work.brain_dump,owner?'SECRET':undefined);
    if (owner) assert.equal(JSON.parse(form.payload().details).brain_dump, 'SECRET');
    else assert.equal(form.payload().details, undefined);
  }
});

test('new and partial drafts give every text field a blank value without losing saved notes', async () => {
  for (const existing of [false, true]) {
    const form = journey(async key => key === 'profile_json' ? {user:{id:7}} : key === 'content_get'
      ? {id:42,doc_type:'experiment',title:'Draft',status:'draft',submitted_by:7,details:JSON.stringify({interest:'Gardening'}),meta:{journey_version:1}}
      : {version:1}, existing ? '?id=42' : '');
    await form.init();
    assert.equal(form.ready, true);
    for (const fields of Object.values(form.fields)) {
      for (const [key] of fields) assert.equal(form.work[key], existing && key === 'interest' ? 'Gardening' : '');
    }
    for (const key of ['story_exploration','story_happened','story_takeaway','location']) assert.equal(form.doc.meta[key], '');
    assert.equal(form.dirty, false);
  }
});

test('journey moments record visits once, regardless of elapsed calendar time', async () => {
  const form = journey(service([])); await form.init();
  form.step = 3; await form.next();
  assert.ok(form.work.exploring_at);
  form.work.exploring_at = '2020-01-01T10:00:00.000Z';
  form.step = 3; await form.next();
  assert.equal(form.work.exploring_at, '2020-01-01T10:00:00.000Z');
  assert.equal(form.work.action_at, undefined);
  form.step = 5; await form.next(); assert.ok(form.work.action_at);
  form.step = 6; await form.next(); assert.ok(form.work.story_at);
  assert.equal(JSON.stringify(form.doc.meta).includes('exploring_at'), false);
});

test('personal timeline handles old drafts and only shows recorded dates, without calendar-derived states', () => {
  const context = vm.createContext({});
  vm.runInContext(readFileSync(new URL('../shared/admin/js/content-management.js', import.meta.url), 'utf8'), context);
  const page = vm.runInContext('contentWorkspace(true)', context);
  page.drafts = [
    {id:1,doc_type:'experiment',title:'Old interest',details:JSON.stringify({start_date:'2020-01-01'})},
    {id:2,doc_type:'experiment',title:'No dates',details:'broken JSON'},
    {id:3,doc_type:'post',title:'Not an experiment'},
    {id:4,doc_type:'experiment',title:'Recent interest',details:JSON.stringify({exploring_at:'2026-11-01T10:00:00Z',action_at:'invalid'})},
  ];
  assert.equal(page.experiments.length, 3);
  assert.equal(page.experiments[0].id, 4);
  assert.equal(page.experiments.find(e => e.id === 1).moments.length, 1);
  assert.equal(page.experiments.find(e => e.id === 2).moments.length, 0);
  assert.equal(page.experiments[0].moments.length, 1);
  const before = JSON.stringify(page.experiments);
  page.filters.docType = 'post'; page.filters.status = 'submitted'; page.page = 2;
  assert.equal(JSON.stringify(page.experiments), before);
  page.personal = false; assert.equal(page.experiments.length, 0);
});


test('calendar aligns project phases to shared months and previews private notes as text', () => {
  const context = vm.createContext({});
  vm.runInContext(readFileSync(new URL('../shared/admin/js/content-management.js', import.meta.url), 'utf8'), context);
  const page = vm.runInContext('contentWorkspace(true)', context);
  page.drafts = [{id:1,doc_type:'experiment',title:'Garden',status:'draft',details:JSON.stringify({
    exploring_at:'2026-01-01',action_at:'2026-02-01',story_at:'2026-02-01',
    week_one_notes:'<script>private notes</script>',week_two_notes:'Tried planting'
  }),meta:{story_exploration:'A garden'}}];
  const chart = page.journeyChart, row = chart.rows[0];
  assert.equal(row.blocks[0].start.getMonth(), 0);
  assert.equal(row.blocks[0].end.getMonth(), 1);
  assert.equal(row.blocks[1].start.getMonth(), 1);
  assert.equal(row.blocks[0].open, false);
  assert.equal(row.blocks[2].open, true);
  assert.equal(row.blocks.length, 3);
  assert.equal(+row.blocks[1].start, +row.blocks[2].start);
  assert.equal(row.blocks[0].notes.find(n => n.label === 'Exploration notes').text, '<script>private notes</script>');
  assert.equal(row.blocks[1].notes[0].text, 'Tried planting');
  page.drafts[0].status = 'submitted'; page.drafts[0].submitted_at = '2026-03-01T00:00:00';
  assert.equal(page.journeyChart.rows[0].blocks[2].open, false);
  assert.equal(page.journeyChart.rows[0].blocks[2].end.getMonth(), 2);
  page.personal = false; assert.equal(page.journeyChart.rows.length, 0);
});


test('an older bookmark resumes using the current row ID before saving', async () => {
  const calls=[];
  const form=journey(async (key,params,payload)=>{
    calls.push({key,params,payload});
    if(key==='profile_json') return {user:{id:7}};
    if(key==='content_get') return {id:99,doc_type:'experiment',title:'Latest',status:'draft',submitted_by:7,details:'{}',meta:{journey_version:1}};
    if(payload) return {...payload,id:100,status:'draft',submitted_by:7};
    return {version:1};
  }, '?id=42');
  await form.init();
  assert.equal(form.id,99);
  form.work.interest='New interest';
  assert.equal(await form.save(),true);
  assert.equal(calls.find(c=>c.key==='content_update').params.id,99);
});
