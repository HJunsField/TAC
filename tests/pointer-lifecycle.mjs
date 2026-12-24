import assert from 'node:assert/strict';
import {beginTabPointer,cancelTabPointer,installResizeCursor} from '../src/workbenchPointer.ts';
class FakeElement extends EventTarget {
  constructor(doc,match=''){super();this.ownerDocument=doc;this.isConnected=true;this.match=match;this.captured=false}
  hasPointerCapture(){return this.captured} releasePointerCapture(){this.captured=false}
  setPointerCapture(){this.captured=true}
  closest(){return this.match?this:null} matches(s){return s===this.match}
}
globalThis.Element=FakeElement;
class Win extends EventTarget {setTimeout(...args){return setTimeout(...args)}}
class Doc extends EventTarget {constructor(){super();this.defaultView=new Win;this.documentElement={dataset:{}};this.visibilityState='visible'}}
const doc=new Doc(),source=new FakeElement(doc),row=new FakeElement(doc,'.divider.row'),col=new FakeElement(doc,'.divider.column'),queue=new FakeElement(doc,'.sftp-queue-divider');
const p=(type,x=0,y=0,id=1,target=null)=>{const e=new Event(type,{cancelable:true});Object.assign(e,{pointerId:id,button:0,buttons:1,clientX:x,clientY:y,isPrimary:true});if(target)Object.defineProperty(e,'target',{value:target});return e};
const role=()=>doc.documentElement.dataset.tacCursor||'';
let drops=0,checks=0;
const check=(value,label)=>{assert.ok(value,label);checks++;console.log('PASS '+label)};
const start=()=>beginTabPointer(p('pointerdown',10,10),source,()=>drops++);
start();check(role()==='','press alone no grabbing');doc.dispatchEvent(p('pointermove',12,12));check(role()==='','under threshold no grabbing');doc.dispatchEvent(p('pointerup',12,12));check(role()===''&&drops===0,'ordinary click no detach');
start();doc.dispatchEvent(p('pointermove',16,10));check(role()==='grabbing','threshold motion closed hand');doc.dispatchEvent(p('pointerup',100,100,9));check(role()==='grabbing','unrelated pointer ignored');doc.dispatchEvent(p('pointermove',10,10));check(role()==='grabbing','drag remains even if pointer returns');doc.dispatchEvent(p('pointerup',100,100));check(role()===''&&drops===1,'release exactly one drop and restore');
for(const method of ['pointercancel','lostpointercapture','blur','visibilitychange','Escape','manual']){start();doc.dispatchEvent(p('pointermove',16,10));assert.equal(role(),'grabbing');if(method==='pointercancel')doc.dispatchEvent(p(method));else if(method==='lostpointercapture')source.dispatchEvent(p(method));else if(method==='blur')doc.defaultView.dispatchEvent(new Event(method));else if(method==='visibilitychange'){doc.visibilityState='hidden';doc.dispatchEvent(new Event(method));doc.visibilityState='visible'}else if(method==='Escape'){const e=new Event('keydown');Object.assign(e,{key:'Escape'});doc.dispatchEvent(e)}else cancelTabPointer();check(role()===''&&drops===1,method+' clears role without drop');doc.dispatchEvent(p('pointerup',100,100));assert.equal(drops,1)}
// Existing native selftest emits a synthetic down/up without intermediate move.
start();doc.dispatchEvent(p('pointerup',100,100));check(role()===''&&drops===2,'existing synthetic pointerup displacement still reaches original drop callback');
const cleanup=installResizeCursor(doc);
for(const [target,expected] of [[row,'col-resize'],[col,'row-resize'],[queue,'row-resize']]){const ev=p('pointerdown',10,10,1,target);doc.dispatchEvent(ev);check(role()===expected&&!ev.defaultPrevented,expected+' visual only, no prevention');doc.dispatchEvent(p('pointerup',10,10,99));check(role()===expected,'unrelated resize pointer ignored');doc.dispatchEvent(p('pointerup',10,10));check(role()==='','resize released');}
doc.dispatchEvent(p('pointerdown',10,10,1,row));cleanup();check(role()==='','unmount clears active resize');doc.dispatchEvent(p('pointerdown',10,10,1,row));check(role()==='','unmount removes document listener');
console.log('PASS '+checks+' mock-event lifecycle checks; no browser, React or native OS tests.');
