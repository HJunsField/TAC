import assert from 'node:assert/strict';
import {proposeSshOrder} from '../src/sshTabOrder.ts';
function ssh(id,epoch='e',kind='active',owned=true){return {key:'ssh:'+id,kind:'ssh',id,instance:epoch,identity:JSON.stringify({id,leaseEpoch:epoch,kind,approvalId:null,owned,closing:false}),title:id,state:'live',liveCount:1,retainedCount:0,blocked:owned?null:'detached'}}
const a=ssh('a'),b=ssh('b'),c=ssh('c'),other={key:'sftp:x',kind:'sftp',id:'x',instance:'g',identity:'g',title:'x',state:'retained',liveCount:0,retainedCount:1,blocked:null},start={rows:[a,b,c,other],layout:'split-A-B'};
assert.deepEqual(proposeSshOrder(start,start,'a','c','after'),['b','c','a']);
assert.deepEqual(proposeSshOrder(start,start,'c','a','before'),['c','a','b']);
assert.equal(proposeSshOrder(start,start,'a','b','before'),null);
assert.equal(proposeSshOrder(start,start,'a','x','after'),null);
assert.equal(proposeSshOrder(start,start,'a','a','after'),null);
assert.equal(proposeSshOrder(start,{...start,layout:'different'},'a','c','after'),null);
assert.equal(proposeSshOrder(start,{...start,rows:[ssh('a','new'),b,c,other]},'a','b','after'),null);
assert.equal(proposeSshOrder(start,{...start,rows:[b,a,c,other]},'a','b','after'),null);
for(const bad of [ssh('a','e','active',false),ssh('a','e','connecting'),{...a,blocked:'pending'},{...a,identity:'bad'},{...a,state:'retained'}]){const x={...start,rows:[bad,b,c,other]};assert.equal(proposeSshOrder(x,x,'a','b','after'),null)}
console.log('SSH visual reorder policy PASS');