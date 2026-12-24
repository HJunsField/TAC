
import assert from 'node:assert/strict';
import {inspectPaste,removeUnsafe,copyBounded,PASTE_LIMIT,CLIPBOARD_LIMIT,seedFixtureClipboard,fixtureClipboardEquals,readClipboard,writeClipboard,clipboardEventAllowed} from '../src/terminalClipboard.ts';
let count=0;
const test=async(name,f)=>{await f();console.log('PASS',name);count++};
await test('literal and empty',()=>{assert.equal(inspectPaste('hello').valid,true);assert.equal(inspectPaste('').valid,false);assert.equal(inspectPaste('한글').bytes,6)});
await test('CRLF CR LF TAB counted without rewriting',()=>{const s='a\r\nb\rc\nd\t';const m=inspectPaste(s);assert.equal(m.lines,4);assert.equal(m.valid,true);assert.equal(removeUnsafe(s),s)});
await test('exact UTF8 boundary with bracket overhead',()=>{assert.equal(inspectPaste('a'.repeat(PASTE_LIMIT)).valid,true);assert.equal(inspectPaste('a'.repeat(PASTE_LIMIT+1)).bounded,false);assert.equal(inspectPaste('한'.repeat(Math.floor(PASTE_LIMIT/3))).valid,true);assert.equal(inspectPaste('한'.repeat(Math.floor(PASTE_LIMIT/3)+1)).bounded,false)});
await test('unsafe C0 ESC DEL C1 bidi lone surrogate rejected, explicit removal',()=>{const s='a\u0000\u001b\u007f\u009b\u202e\u2066\ud800\t\r\nb';assert.equal(inspectPaste(s).unsafe,7);assert.equal(inspectPaste(s).valid,false);assert.equal(removeUnsafe(s),'a\t\r\nb');assert.equal(inspectPaste(removeUnsafe(s)).valid,true)});
await test('copy bound exact and multibyte refusal',()=>{assert.equal(copyBounded('a'.repeat(CLIPBOARD_LIMIT)),true);assert.equal(copyBounded('a'.repeat(CLIPBOARD_LIMIT+1)),false);assert.equal(copyBounded('한'.repeat(CLIPBOARD_LIMIT/3+1)),false)});
let reads=0,writes=0;
Object.defineProperty(globalThis,'document',{value:{documentElement:{dataset:{tacG03Test:'1'}}},configurable:true});
Object.defineProperty(globalThis,'navigator',{value:{clipboard:{readText:async()=>{reads++;return 'synthetic browser value'},writeText:async()=>{writes++}}},configurable:true});
await test('fixture mock clipboard does not touch browser adapter',async()=>{assert.equal(seedFixtureClipboard('fixture only',true),true);assert.equal(await readClipboard(true),'fixture only');await writeClipboard('selected',true);assert.equal(fixtureClipboardEquals('selected',true),true);assert.equal(reads+writes,0)});
await test('ordinary test dataset denies real clipboard even if fixture flag false',async()=>{await assert.rejects(()=>readClipboard(false));await assert.rejects(()=>writeClipboard('never',false));assert.equal(seedFixtureClipboard('foreign',false),false);assert.equal(reads+writes,0)});
await test('fixture synthetic event only and real trusted event only',async()=>{assert.equal(clipboardEventAllowed({isTrusted:false},true),true);assert.equal(clipboardEventAllowed({isTrusted:true},true),false);assert.equal(clipboardEventAllowed({isTrusted:true},false),false);delete document.documentElement.dataset.tacG03Test;assert.equal(clipboardEventAllowed({isTrusted:false},false),false);assert.equal(clipboardEventAllowed({isTrusted:true},false),true);assert.equal(seedFixtureClipboard('no',true),false)});
await test('normal browser adapter invoked only by explicit function in mock',async()=>{assert.equal(await readClipboard(false),'synthetic browser value');await writeClipboard('chosen',false);assert.equal(reads,1);assert.equal(writes,1);await assert.rejects(()=>writeClipboard('a'.repeat(CLIPBOARD_LIMIT+1),false));assert.equal(writes,1)});
console.log('clipboard pure/mock adapter tests:',count);
