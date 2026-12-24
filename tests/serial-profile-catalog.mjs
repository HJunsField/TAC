import assert from 'node:assert/strict';
import {emptyCatalog,filteredSerialProfiles,ROOT} from '../src/profileCatalog.ts';
const settings={baud:9600,dataBits:8,parity:'none',stopBits:1,flow:'none',lineEnding:'crlf',localEcho:false};
const c={...emptyCatalog,serialProfiles:[{id:'a',name:'Mock A',mode:'mock',fixture:'loopback-1',generation:'a',settings},{id:'b',name:'Physical B',mode:'physical',fixture:null,generation:'b',settings:{...settings,baud:115200}}]};
const ids=v=>v.map(x=>x.id);
assert.deepEqual(ids(filteredSerialProfiles(c,'serial',null,false)),['a','b']);assert.deepEqual(ids(filteredSerialProfiles(c,'mock 9600',ROOT,false)),['a']);assert.deepEqual(ids(filteredSerialProfiles(c,'physical 115200',null,false)),['b']);assert.deepEqual(ids(filteredSerialProfiles(c,'foo',null,false)),[]);assert.deepEqual(ids(filteredSerialProfiles(c,'',null,true)),[]);assert.deepEqual(ids(filteredSerialProfiles(c,'','another-folder',false)),[]);assert.deepEqual(c.profiles,[]);console.log('PASS independent Serial profile metadata filter/root/capability labels; no SSH profile or implied favorite/folder support (source only).');
