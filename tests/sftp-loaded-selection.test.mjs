import assert from 'node:assert/strict';
import {pathToFileURL} from 'node:url';
const {visibleLoaded,newSelection,reconcileSelection,applySelection,selectionCounts,MAX_LOADED_ROWS}=await import(pathToFileURL(process.argv[2]).href);
const id=n=>`10000000-0000-4000-8000-${String(n).padStart(12,'0')}`;
const scope={sessionId:id(9991),pageEpoch:id(9992),owner:'main',controllerInstance:id(9993),displayPath:'/fixture',loadedVersion:1};
const row=(n,name,kind='file',size=10)=>({id:id(n),name,kind,size});
const p={scope,hasMore:true,rows:[row(1,'Report.TXT'),row(2,'error-log.txt'),row(3,'자료-한글.txt'),row(4,'archive','directory',null),row(5,'link.txt','other',null),row(6,'Report.TXT'),row(7,'file[1].txt'),row(8,'a+b(1).txt'),row(9,'file\\x80.txt'),row(10,'bad\u202e.txt'),row(11,'cafe\u0301.txt'),row(12,'😀.txt')]};
const clone=structuredClone,names=v=>v.rows.map(r=>r.name),original=clone(p);
const all=visibleLoaded(p,'');assert.equal(all.loadedCount,p.rows.length);assert.equal(all.visibleCount,p.rows.length);assert(all.hasMore);
assert.equal(all.eligibleIds.includes(id(9)),false);assert.equal(all.eligibleIds.includes(id(5)),false);assert.equal(all.eligibleIds.includes(id(10)),false);assert.equal(all.eligibleIds.filter(x=>x===id(1)).length,1);assert.equal(all.eligibleIds.includes(id(6)),true);
assert.deepEqual(names(visibleLoaded(p,'REPORT')),['Report.TXT','Report.TXT']);
assert.deepEqual(names(visibleLoaded(p,'*.TXT error')),['error-log.txt']);
assert.deepEqual(names(visibleLoaded(p,'자료 한글')),['자료-한글.txt']);
assert.deepEqual(names(visibleLoaded(p,'café')),['cafe\u0301.txt']);
assert.deepEqual(names(visibleLoaded(p,'?.txt')),['😀.txt']);
assert.deepEqual(names(visibleLoaded(p,'file[1]')),['file[1].txt']);
assert.deepEqual(names(visibleLoaded(p,'a+b(1)')),['a+b(1).txt']);
assert.throws(()=>visibleLoaded(p,'\\x80'));assert.throws(()=>visibleLoaded(p,'../folder'));assert.throws(()=>visibleLoaded(p,'a/b'));assert.throws(()=>visibleLoaded(p,'a\uFFFD'));assert.throws(()=>visibleLoaded(p,'a\u00ad'));
assert.deepEqual(names(visibleLoaded(p,'report*')),['Report.TXT','Report.TXT']);
assert.deepEqual(names(visibleLoaded(p,'*log*')),['error-log.txt']);
assert.deepEqual(names(visibleLoaded(p,'report*.tx?')),['Report.TXT','Report.TXT']);
assert.equal(visibleLoaded(p,'***').visibleCount,p.rows.length);assert.equal(visibleLoaded(p,'*','directory').visibleCount,1);assert.equal(visibleLoaded(p,'','other').eligibleIds.length,0);
for(const q of ['a\t','a\n','a\u202e','a\u200b','a\ud800','a\u0000','a\\*','a\\?', 'a'.repeat(121),'x'.repeat(65),'a b c d e f g h i','*'.repeat(17)])assert.throws(()=>visibleLoaded(p,q));
let sel=newSelection(all);sel=applySelection(all,sel,all.stamp,{kind:'toggle',id:id(1)});assert.deepEqual(sel.ids,[id(1)]);
sel=applySelection(all,sel,all.stamp,{kind:'toggle',id:id(6)});assert.deepEqual(sel.ids,[id(1),id(6)]); // identical display names remain exact distinct IDs
for(const x of [5,10,999])assert.throws(()=>applySelection(all,sel,all.stamp,{kind:'toggle',id:id(x)}));
const ranged=applySelection(all,newSelection(all),all.stamp,{kind:'range',from:id(2),to:id(4)});assert.deepEqual(ranged.ids,[id(2),id(3),id(4)]);assert.throws(()=>applySelection(all,ranged,all.stamp,{kind:'range',from:id(999),to:id(4)}));sel=applySelection(all,sel,all.stamp,{kind:'all-visible'});assert.deepEqual(sel.ids,all.eligibleIds);
sel=applySelection(all,sel,all.stamp,{kind:'invert-visible'});assert.deepEqual(sel.ids,[]);
sel=applySelection(all,sel,all.stamp,{kind:'all-visible'});
const filtered=visibleLoaded(p,'report');const narrow=reconcileSelection(filtered,sel);assert.deepEqual(narrow.ids,[id(1),id(6)]);
assert.throws(()=>applySelection(filtered,narrow,all.stamp,{kind:'all-visible'}));assert.throws(()=>applySelection(filtered,sel,filtered.stamp,{kind:'all-visible'}));
const inverted=applySelection(filtered,narrow,filtered.stamp,{kind:'invert-visible'});assert.deepEqual(inverted.ids,[]);
assert.deepEqual(reconcileSelection(all,narrow).ids,[id(1),id(6)]); // previously hidden selections never restored
const folder=visibleLoaded(p,'','directory'),folderSel=applySelection(folder,newSelection(folder),folder.stamp,{kind:'all-visible'});assert.deepEqual(selectionCounts(folder,folderSel),{selected:1,files:0,directories:1,visible:1,loaded:p.rows.length,hasMore:true});
for(const change of [{sessionId:id(9001)},{pageEpoch:id(9002)},{controllerInstance:id(9003)},{displayPath:'/other'},{loadedVersion:2}]){
 const moved=visibleLoaded({...p,scope:{...scope,...change}},'');
 assert.deepEqual(reconcileSelection(moved,sel).ids,[]);assert.throws(()=>applySelection(moved,sel,all.stamp,{kind:'clear'}))
}
const child=visibleLoaded({...p,scope:{...scope,owner:'child'}},'');assert.deepEqual(reconcileSelection(child,sel).ids,[]);assert.throws(()=>applySelection(child,sel,all.stamp,{kind:'clear'}));assert.throws(()=>visibleLoaded({...p,scope:{...scope,owner:'unknown'}},''));
assert.throws(()=>visibleLoaded({...p,rows:[...p.rows,p.rows[0]]},''));
assert.throws(()=>visibleLoaded({...p,rows:[{...p.rows[0],id:'foreign-display-name'}]},''));
assert.throws(()=>visibleLoaded({...p,rows:[row(1,'x'.repeat(2049))]},''));
assert.throws(()=>reconcileSelection(filtered,{...sel,ids:[id(999)]}));
assert.throws(()=>applySelection(all,{...sel,ids:[id(1),id(1)]},all.stamp,{kind:'clear'}));
assert.throws(()=>applySelection(all,{...sel,ids:[id(999)]},all.stamp,{kind:'clear'}));
assert.throws(()=>applySelection({...all,eligibleIds:[id(999)]},sel,all.stamp,{kind:'all-visible'}));
const many={scope,hasMore:true,rows:Array.from({length:MAX_LOADED_ROWS},(_,i)=>row(i+100,'file-'+String(i)+'.log'))};
const large=visibleLoaded(many,'*.log');assert.equal(large.visibleCount,512);assert.equal(applySelection(large,newSelection(large),large.stamp,{kind:'all-visible'}).ids.length,512);
assert.throws(()=>visibleLoaded({...many,rows:[...many.rows,row(999,'extra')]},''));
assert.throws(()=>reconcileSelection(large,{stamp:large.stamp,ids:Array.from({length:513},(_,i)=>id(i+100))}));
const appendedPage={...p,scope:{...scope,loadedVersion:2},rows:[...p.rows,row(13,'new.txt')]};const appended=visibleLoaded(appendedPage,'');
assert.deepEqual(reconcileSelection(appended,sel).ids,[]); // next clears even if actor kept same epoch
assert.deepEqual(p,original); // input page remains unchanged
console.log('PASS generated loaded-list query/wildcard/unicode and visible exact selection scopes/caps/stale/duplicate/foreign; 512 loaded rows; no network or actions');
