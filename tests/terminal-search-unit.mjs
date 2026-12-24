import assert from 'node:assert/strict';
import {Worker} from 'node:worker_threads';
import {searchLines,MAX_QUERY} from '../src/terminalSearchEngine.ts';
import {snapshotTerminal,offsetAnchor,hitCells} from '../src/terminalSearchBuffer.ts';
let checks=0;
const test=(label,fn)=>{fn();checks++;console.log('PASS '+label)};
const options={query:'alpha',regex:false,matchCase:false,direction:'next',anchor:{group:0,offset:0},strict:false};
test('case-insensitive literal, first match and exact count',()=>assert.deepEqual(searchLines(['Alpha beta','alpha Alpha'],options),{hit:{group:0,start:0,end:5,index:1},total:3}));
test('case-sensitive literal',()=>assert.equal(searchLines(['Alpha alpha'],{...options,matchCase:true}).hit.start,6));
test('next strict and wrap',()=>{assert.equal(searchLines(['alpha alpha'],{...options,strict:true}).hit.index,2);assert.equal(searchLines(['alpha alpha'],{...options,strict:true,anchor:{group:0,offset:6}}).hit.index,1)});
test('previous strict and wrap',()=>{assert.equal(searchLines(['alpha alpha'],{...options,direction:'previous',strict:true,anchor:{group:0,offset:6}}).hit.index,1);assert.equal(searchLines(['alpha alpha'],{...options,direction:'previous',strict:true}).hit.index,2)});
test('regular expression alternation, Unicode and case',()=>assert.equal(searchLines(['오류 ERROR','실패 ok'],{...options,regex:true,query:'오류|error|실패'}).total,3));
test('literal metacharacters escaped',()=>assert.equal(searchLines(['a+b[1] aab1'],{...options,query:'a+b[1]'}).total,1));
test('invalid pattern is explicit no-match error',()=>assert.ok(searchLines(['abc'],{...options,regex:true,query:'['}).error));
test('zero-width regex progresses across surrogate pair, no fake highlight',()=>assert.equal(searchLines(['😀x'],{...options,regex:true,query:'(?=.)'}).total,0));
test('query length and empty guard',()=>{assert.ok(searchLines(['x'],{...options,query:'x'.repeat(MAX_QUERY+1)}).error);assert.equal(searchLines(['a'],{...options,query:''}).total,0)});
test('hard line not implicitly joined',()=>assert.equal(searchLines(['abc','def'],{...options,query:'cd'}).total,0));
const cell=(chars,width=1)=>({getChars:()=>chars,getWidth:()=>width});
const row=(cells,isWrapped=false)=>({isWrapped,getCell:i=>cells[i]});
const mkTerm=(rows,cols=4)=>({cols,buffer:{active:{type:'normal',length:rows.length,getLine:i=>rows[i]}}});
test('wrapped rows search across same logical line, cell mapping',()=>{
    const snap=snapshotTerminal(mkTerm([row([cell('a'),cell('b'),cell('c'),cell('d')]),row([cell('e'),cell('f'),cell(''),cell('')],true),row([cell('g'),cell(''),cell(''),cell('')])]));
    assert.deepEqual(snap.lines.map(x=>x.text),['abcdef','g']);
    const hit=searchLines(snap.lines.map(x=>x.text),{...options,query:'de'}).hit;
    assert.deepEqual(hitCells(snap,hit),{start:3,end:5,text:'de'});
    assert.deepEqual(offsetAnchor(snap,4),{group:0,offset:4});
});
test('wide and combining cells map UTF16 to terminal cols',()=>{
    const snap=snapshotTerminal(mkTerm([row([cell('한',2),cell('',0),cell('e\u0301'),cell('x')])]));
    const hit=searchLines(snap.lines.map(x=>x.text),{...options,query:'한e\u0301'}).hit;
    assert.deepEqual(hitCells(snap,hit),{start:0,end:3,text:'한e\u0301'});
});
test('recent-buffer cell limit, hard trailing blank stripped',()=>{
    const r=row([cell('x'),cell(''),cell(''),cell('')]);const snap=snapshotTerminal({cols:4,buffer:{active:{type:'normal',length:100001,getLine:()=>r}}});
    assert.equal(snap.limited,true);assert.equal(snap.lines.length,100000);assert.equal(snap.lines[0].text,'x');assert.equal(snap.lines[0].starts[0],4);
});
// A catastrophic pattern stays in a worker rather than blocking the UI thread.
// This is Node worker isolation proof, not WebView worker execution proof.
const worker=new Worker(`import {parentPort,workerData} from 'node:worker_threads'; import {searchLines} from ${JSON.stringify(new URL('../src/terminalSearchEngine.ts',import.meta.url).href)}; parentPort.postMessage(searchLines(['a'.repeat(40000)+'!'],workerData));`,{eval:true,workerData:{...options,query:'(a+)+$',regex:true}});
let responded=false;worker.once('message',()=>responded=true);
await new Promise(resolve=>setTimeout(resolve,150));
assert.equal(responded,false);await worker.terminate();checks++;console.log('PASS catastrophic regex worker terminated without main thread hang (Node stand-in)');
console.log(`PASS ${checks} source-only tests. Actual xterm/WebView/native IPC NOT exercised.`);
