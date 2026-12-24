
import assert from 'node:assert/strict';
import {ROOT,folderPath,orderedFolders,descendantIds,filteredProfiles} from '../src/profileCatalog.ts';
const f=(id,parentId,name,position)=>({id,parentId,name,position});
const p=(id,name,host,username,port)=>({id,name,host,username,port});
const m=(profileId,folderId,favorite,position,tags=[])=>({profileId,folderId,favorite,position,tags});
const c={revision:1,folders:[f('archive',null,'Archive',2),f('ops','lab','운영 장비',0),f('lab',null,'Lab',1)],profiles:[p('a','Alpha','127.0.0.1','admin',22),p('b','Beta','::1','fixture',2222),p('c','Gamma','metadata.test','demo',22)],entries:[m('a','ops',true,1,['핵심']),m('b','ops',false,0,['TEST']),m('c',null,false,0)]};
let count=0;function test(n,f){f();console.log('PASS',n);count++}
const ids=x=>x.map(p=>p.id);
test('nested folder ordering and path',()=>{assert.deepEqual(orderedFolders(c.folders).map(x=>x.folder.id),['lab','ops','archive']);assert.equal(folderPath(c.folders,'ops'),'Lab / 운영 장비')});
test('root and parent subtree independent',()=>{assert.deepEqual(ids(filteredProfiles(c,'',ROOT,false)),['c']);assert.deepEqual(ids(filteredProfiles(c,'','lab',false)),['b','a']);assert.deepEqual([...descendantIds(c.folders,'lab')],['lab','ops'])});
test('exact sibling ordering over label order',()=>assert.deepEqual(ids(filteredProfiles(c,'',null,false)),['c','b','a']));
test('metadata search across protocol host user group tags',()=>{assert.deepEqual(ids(filteredProfiles(c,'SSH 127.0.0.1 ADMIN',null,false)),['a']);assert.deepEqual(ids(filteredProfiles(c,'운영 장비',null,false)),['b','a']);assert.deepEqual(ids(filteredProfiles(c,'핵심',null,false)),['a']);assert.deepEqual(ids(filteredProfiles(c,'::1 2222 fixture',null,false)),['b'])});
test('favorites and query combine, no false results',()=>{assert.deepEqual(ids(filteredProfiles(c,'',null,true)),['a']);assert.deepEqual(ids(filteredProfiles(c,'Beta',null,true)),[]);assert.deepEqual(ids(filteredProfiles(c,'unknown',null,false)),[])});
test('defensive cycle rendering bounded',()=>{const f=[{id:'x',parentId:'y',name:'X',position:0},{id:'y',parentId:'x',name:'Y',position:0}];assert.equal(orderedFolders(f).length,0);assert.equal(folderPath(f,'x').split(' / ').length,2)});
console.log('profile catalog pure tests:',count);
