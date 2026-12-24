import type {VisiblePage,ViewStamp,LoadedRow} from './sftpLoadedSelection';
// D02.01/.05: formatting and exact loaded-row read only. No invoke, path lookup, content, network or mutation.
export type EntryType='file'|'directory'|'symlink'|'other';
export type MetadataRow=LoadedRow&{sizeExact?:string|null;entryType?:EntryType|null;hidden?:boolean|null;mtime?:number|null;mode?:number|null;uid?:number|null;gid?:number|null};
export type DetailToken={stamp:ViewStamp;detailVersion:number;id:string};
export type Field<T>={state:'known';value:T}|{state:'unknown'|'invalid';value:null};
export type Permissions={octal:string;symbolic:string};
export type DetailView={id:string;name:string;kind:LoadedRow['kind'];entryType:Field<EntryType>;hidden:Field<boolean>;size:Field<string>;mtimeUtc:Field<string>;permissions:Field<Permissions>;uid:Field<string>;gid:Field<string>};
const MAX_ROWS=512,MAX_NAME=2048,MAX_PATH=8192;
const uuid=(s:unknown):s is string=>typeof s==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s);
const known=<T>(value:T):Field<T>=>({state:'known',value});
const absent=<T>(x:unknown):Field<T>=>({state:x===undefined||x===null?'unknown':'invalid',value:null});
const typeKnown=(x:unknown):x is EntryType=>x==='file'||x==='directory'||x==='symlink'||x==='other';
const kindKnown=(x:unknown)=>x==='file'||x==='directory'||x==='other';
const uint32=(x:unknown):x is number=>typeof x==='number'&&Number.isInteger(x)&&x>=0&&x<=0xffffffff;
const safeVersion=(x:unknown)=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=0;
const safeText=(s:unknown,max:number):s is string=>typeof s==='string'&&s.length>0&&s.length<=max&&!/[\u0000-\u001f\u007f-\u009f\ud800-\udfff\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff\ufffd\p{Cf}]/u.test(s);
export function exactSize(x:unknown):Field<string>{
 // Never recover a rounded native JS number. Exact integer decimal only, capped u64.
 if(typeof x!=='string'||x.length>20||! /^(0|[1-9][0-9]*)$/.test(x)||BigInt(x)>18446744073709551615n)return absent(x);
 return known(x);
}
export function utcMtime(x:unknown):Field<string>{
 // SFTP mtime is unsigned whole seconds. ISO UTC with Z, exact native u32 seconds.
 if(!uint32(x))return absent(x);
 return known(new Date(Number(x)*1000).toISOString());
}
export function numericOwner(x:unknown):Field<string>{return uint32(x)?known(String(x)):absent(x)}
export function entryTypeField(x:unknown,kind:LoadedRow['kind']):Field<EntryType>{
 if(!typeKnown(x))return absent(x);
 if(x==='other'||x==='symlink')return kind==='other'?known(x):absent(x);
 return kind===x?known(x):absent(x);
}
export function permissionField(mode:unknown,kind:LoadedRow['kind'],entryType:Field<EntryType>):Field<Permissions>{
 if(!uint32(mode)||mode>0xffff||entryType.state==='invalid')return absent(mode);
 const typeBits=mode&0xf000,perm=mode&0o7777;
 if(typeBits){
  const posix:Record<number,EntryType>={0x8000:'file',0x4000:'directory',0xa000:'symlink',0x1000:'other',0x2000:'other',0x6000:'other',0xc000:'other'};
  const explicit=posix[typeBits];if(!explicit||entryTypeField(explicit,kind).state!=='known'||(entryType.state==='known'&&entryType.value!==explicit))return absent(mode);
 }
 let symbolic='';for(let i=0;i<3;i++){
  const b=(perm>>(6-i*3))&7,special=perm&(0o4000>>i);
  symbolic+=(b&4?'r':'-')+(b&2?'w':'-')+(special?(i===2?(b&1?'t':'T'):(b&1?'s':'S')):(b&1?'x':'-'));
 }
 return known({octal:perm.toString(8).padStart(3,'0'),symbolic});
}
function formatRow(row:MetadataRow):DetailView{
 const entryType=entryTypeField(row.entryType,row.kind);
 // No owner/path/type inference. Explicit native link attributes are just that, never target metadata.
 return{id:row.id,name:row.name,kind:row.kind,entryType,hidden:typeof row.hidden==='boolean'?known(row.hidden):absent(row.hidden),size:exactSize(row.sizeExact),mtimeUtc:utcMtime(row.mtime),permissions:permissionField(row.mode,row.kind,entryType),uid:numericOwner(row.uid),gid:numericOwner(row.gid)};
}
function checkedStamp(stamp:ViewStamp){const s=stamp?.scope;if(!s||!uuid(s.sessionId)||!uuid(s.pageEpoch)||(s.owner!=='main'&&s.owner!=='child')||!uuid(s.controllerInstance)||!safeVersion(s.loadedVersion)||typeof s.displayPath!=='string'||s.displayPath.length>MAX_PATH||!s.displayPath.startsWith('/')||typeof stamp.query!=='string'||stamp.query.length>240||!(stamp.kind==='all'||kindKnown(stamp.kind)))throw Error('invalid detail scope')}
function sameStamp(a:ViewStamp,b:ViewStamp){const x=a.scope,y=b.scope;return x.sessionId===y.sessionId&&x.pageEpoch===y.pageEpoch&&x.owner===y.owner&&x.controllerInstance===y.controllerInstance&&x.loadedVersion===y.loadedVersion&&x.displayPath===y.displayPath&&a.query===b.query&&a.kind===b.kind}
function sameRow(a:LoadedRow,b:LoadedRow){return a.id===b.id&&a.name===b.name&&a.kind===b.kind}
function checkedRows(current:VisiblePage,rawRows:MetadataRow[],id:string){
 checkedStamp(current.stamp);
 if(!uuid(id)||!Array.isArray(rawRows)||!Array.isArray(current.rows)||rawRows.length>MAX_ROWS||current.rows.length>MAX_ROWS||current.loadedCount!==rawRows.length||current.visibleCount!==current.rows.length)throw Error('invalid detail row registry');
 const map=new Map<string,MetadataRow>();for(const r of rawRows){if(!r||!uuid(r.id)||typeof r.name!=='string'||!r.name.length||r.name.length>MAX_NAME||!kindKnown(r.kind)||map.has(r.id))throw Error('duplicate or invalid loaded row');map.set(r.id,r)}
 const seen=new Set<string>();for(const r of current.rows){const raw=r&&map.get(r.id);if(!raw||!sameRow(raw,r)||seen.has(r.id))throw Error('foreign or duplicate visible row');seen.add(r.id)}
 const row=map.get(id);if(!row||!seen.has(id)||!safeText(row.name,MAX_NAME))throw Error('row unavailable for visible details');
 return row;
}
/** Caller must pass actual current view and raw actor listing, never saved old objects.
 * detailVersion advances before filter/close/nav requests, even same query/page ABA. */
export function openLoadedDetail(current:VisiblePage,rawRows:MetadataRow[],detailVersion:number,id:string):DetailToken{
 if(!safeVersion(detailVersion))throw Error('invalid detail version');checkedRows(current,rawRows,id);
 return{stamp:{scope:{...current.stamp.scope},query:current.stamp.query,kind:current.stamp.kind},detailVersion,id};
}
export function readLoadedDetail(current:VisiblePage,rawRows:MetadataRow[],detailVersion:number,token:DetailToken):DetailView{
 checkedStamp(current.stamp);checkedStamp(token?.stamp);
 if(!safeVersion(detailVersion)||detailVersion!==token.detailVersion||!sameStamp(current.stamp,token.stamp))throw Error('loaded detail scope changed');
 return formatRow(checkedRows(current,rawRows,token.id));
}
export function validLoadedDetail(current:VisiblePage|null,rawRows:MetadataRow[],detailVersion:number,token:DetailToken|null):DetailView|null{if(!current||!token)return null;try{return readLoadedDetail(current,rawRows,detailVersion,token)}catch{return null}}
