import assert from 'node:assert/strict';
import {pathToFileURL} from 'node:url';
const {chooseDevelopmentProbe}=await import(pathToFileURL(process.argv[2]).href);
async function run(f,o){const calls=[];const result=await chooseDevelopmentProbe(async c=>{calls.push(c);const v=c==='selftest_port'?f:o;if(v instanceof Error)throw v;return v});assert.deepEqual(calls.sort(),['ordinary_probe_port','selftest_port']);return result}
assert.equal(await run(null,null),null);
assert.equal(await run(12345,null),'fixture');
assert.equal(await run(null,54321),'ordinary');
assert.equal(await run(1,65535),null);
assert.equal(await run(0,-1),null);
assert.equal(await run('12345',null),null);
assert.equal(await run(65536,1),'ordinary');
assert.equal(await run(3.5,undefined),null);
assert.equal(await run(new Error('denied'),123),'ordinary');
assert.equal(await run(new Error('denied'),new Error('denied')),null);
console.log('Native capability lazy-probe routing TEN generated cases PASS');
