import test from 'node:test';
import assert from 'node:assert/strict';
import {memoizedDialogLoader,scheduleUtilityDialogWarmup} from '../src/dialogWarmup.ts';
const flush=async()=>{for(let i=0;i<8;i++)await Promise.resolve()};
test('concurrent preload and first click share one module promise',async()=>{
 let count=0,resolve;const load=memoizedDialogLoader(()=>{count++;return new Promise(r=>{resolve=r})});
 const a=load(),b=load();assert.equal(a,b);await flush();assert.equal(count,1);resolve('module');assert.equal(await a,'module');assert.equal(await load(),'module');assert.equal(count,1);
});
test('a failed warmup is retryable',async()=>{
 let count=0;const load=memoizedDialogLoader(async()=>{if(++count===1)throw Error('first');return 'module'});
 await assert.rejects(load(),/first/);assert.equal(await load(),'module');assert.equal(count,2);
});
test('staged warmup waits for initial delay and idle, then loads exactly two sequential modules',async()=>{
 const queue=[],idle=[],events=[];scheduleUtilityDialogWarmup([async()=>{events.push('appearance')},async()=>{events.push('log')}],{visible:()=>true,after:(ms,cb)=>queue.push([ms,cb]),idle:cb=>idle.push(cb)});
 assert.deepEqual(events,[]);assert.equal(queue[0][0],650);queue.shift()[1]();assert.deepEqual(events,[]);idle.shift()();await flush();assert.deepEqual(events,['appearance']);assert.equal(queue[0][0],300);queue.shift()[1]();idle.shift()();await flush();assert.deepEqual(events,['appearance','log']);assert.equal(queue.length,0);
});
test('a hidden window does not warm modules',async()=>{
 let visible=true,calls=0;const queue=[],idle=[];scheduleUtilityDialogWarmup([async()=>{calls++}],{visible:()=>visible,after:(ms,cb)=>queue.push(cb),idle:cb=>idle.push(cb)});queue.shift()();visible=false;idle.shift()();await flush();assert.equal(calls,0);
});
test('warmup failure does not prevent the second module',async()=>{
 const queue=[],idle=[],calls=[];scheduleUtilityDialogWarmup([async()=>{calls.push(1);throw Error('load')},async()=>{calls.push(2)}],{visible:()=>true,after:(ms,cb)=>queue.push(cb),idle:cb=>idle.push(cb)});queue.shift()();idle.shift()();await flush();queue.shift()();idle.shift()();await flush();assert.deepEqual(calls,[1,2]);
});
