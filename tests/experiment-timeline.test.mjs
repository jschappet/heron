import {test} from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import {readFileSync} from 'node:fs';

test('timeline renders safe phase controls, previews notes, updates and destroys the library instance', () => {
  let instance;
  const previews = [];
  const node = tag => ({tag,children:[],attributes:{},events:{},appendChild(child){this.children.push(child);},setAttribute(k,v){this.attributes[k]=v;},addEventListener(k,v){this.events[k]=v;}});
  class Timeline {
    constructor(host, items, groups, options) { Object.assign(this,{host,items,groups,options,events:{}}); instance=this; }
    on(name, callback) {this.events[name]=callback;}
    getItemRange() {return {min:this.items[0]?.start,max:this.items.at(-1)?.end};}
    setWindow(start,end) {this.range={start:new Date(start),end:new Date(end)};}
    getWindow() {return this.range;}
    zoomIn(amount) {this.zoom=amount;}
    zoomOut(amount) {this.zoom=-amount;}
    setData(data) {Object.assign(this,data);}
    destroy() {this.destroyed=true;}
  }
  const context=vm.createContext({window:{vis:{Timeline}},document:{createElement:node}});
  vm.runInContext(readFileSync(new URL('../shared/admin/js/experiment-timeline.js',import.meta.url),'utf8'),context);
  const phase={key:'action',title:'<img src=x onerror=bad()>',label:'Action',start:new Date('2026-01-01T12:00:00'),end:new Date('2026-02-01T12:00:00'),open:true,dates:'January – open phase',notes:[{label:'Notes',text:'<script>secret</script>'}]};
  const rows=[{id:1,title:phase.title,blocks:[phase]},{id:2,title:'Undated',blocks:[]}];
  const chart=context.window.createExperimentTimeline({},rows,p=>previews.push(p),id=>`/my/experiment/?id=${id}`);
  assert.equal(instance.groups.length,2);
  assert.equal(instance.items[0].type,'range');
  assert.equal(instance.options.editable,false);
  assert.equal(instance.options.showCurrentTime,false);
  const button=instance.options.template(instance.items[0]);
  assert.equal(button.tag,'button');
  assert.equal(button.attributes['aria-controls'],'journey-phase-notes');
  button.events.focus(); assert.equal(previews.at(-1),phase);
  instance.events.itemover({item:'1:action'}); assert.equal(previews.at(-1),phase);
  instance.events.select({items:['1:action']}); assert.equal(previews.at(-1),phase);
  const label=instance.options.groupTemplate(instance.groups[0]);
  assert.equal(label.children[0].textContent,phase.title);
  assert.equal(label.children[0].href,'/my/experiment/?id=1');
  assert.equal(instance.options.groupTemplate(instance.groups[1]).children[1].tag,'small');
  chart.zoomIn(); assert.equal(instance.zoom,.4);
  chart.zoomOut(); assert.equal(instance.zoom,-.4);
  const before=+instance.range.start; chart.later(); assert.ok(+instance.range.start>before);
  chart.earlier(); assert.equal(+instance.range.start,before);
  chart.update([{...rows[0],blocks:[{...phase,end:null,open:false}]}]);
  assert.equal(instance.items[0].type,'box');
  chart.destroy(); assert.equal(instance.destroyed,true);
});
