import assert from 'node:assert/strict';
import {readFile,readdir} from 'node:fs/promises';
import {join} from 'node:path';
const [mode,root]=process.argv.slice(2);
assert.ok(['development','release'].includes(mode));
const files=(await readdir(join(root,'assets'))).filter(f=>f.endsWith('.js'));
const html=await readFile(join(root,'index.html'),'utf8');
const entry=html.match(/<script[^>]+src="(?:\.\/|\/)?assets\/([^"]+\.js)"/)?.[1];
assert.ok(entry);
const contents=new Map(await Promise.all(files.map(async f=>[f,await readFile(join(root,'assets',f),'utf8')])));
const markers=[['selftest','selftest_profile_restart_result'],['ordinaryProbe','ordinary_probe_profile_probe'],['childtest','child_debug_geometry']];
for(const [module,marker] of markers){
 const assigned=files.filter(f=>f.startsWith(module+'-'));
 assert.ok(!contents.get(entry).includes(marker),marker+' absent from entry');
 assert.ok(!html.includes(module+'-'),module+' not eagerly preloaded');
 if(mode==='release'){
  assert.equal(assigned.length,0,module+' absent in release build');
  assert.ok([...contents.values()].every(x=>!x.includes(marker)),marker+' absent in all release JS')
 }else{
  assert.equal(assigned.length,1,module+' exactly one generated chunk');
  assert.ok(contents.get(assigned[0]).includes(marker),marker+' found in own lazy chunk')
 }
}
console.log('VERIFY BUILD GRAPH '+mode+' PASS '+JSON.stringify({entry,files,markers:markers.map(x=>x[1])}));
