// D02.02/.03: pure filter/selection of rows already loaded by the v53 actor.
// No invoke/fetch/poll/path lookup/transfer/mutation, no file or recursive search.
// Native opaque UUID + page epoch remain authority; displayed path/name never become identity.
export type Kind='file'|'directory'|'other';
export type KindFilter='all'|Kind;
export type LoadedRow={id:string;name:string;kind:Kind;size:number|null};
export type Scope={
 sessionId:string;pageEpoch:string;owner:'main'|'child';controllerInstance:string;
 // Native Page.path is escaped display only; exact_path is intentionally not serialized.
 displayPath:string;
 // Increment on accepted new/append/reset/navigation/refresh actor response or controller replacement.
 loadedVersion:number;
};
export type LoadedPage={scope:Scope;rows:LoadedRow[];hasMore:boolean};
export type ViewStamp={scope:Scope;query:string;kind:KindFilter};
export type VisiblePage={stamp:ViewStamp;rows:LoadedRow[];eligibleIds:string[];loadedEligibleIds:string[];loadedCount:number;visibleCount:number;hasMore:boolean;kindCounts:Record<Kind,number>};
export type Selection={stamp:ViewStamp;ids:string[]};
export type SelectionAction={kind:'toggle';id:string}|{kind:'range';from:string;to:string}|{kind:'replace';ids:string[]}|{kind:'all-visible'}|{kind:'invert-visible'}|{kind:'clear'};
export const MAX_LOADED_ROWS=512; // v53 worker evicts old identities at >512 and resets native page epoch.
export const MAX_QUERY_BYTES=480;
export const MAX_QUERY_POINTS=120;
const MAX_TERMS=8,MAX_TERM_POINTS=64,MAX_WILDCARDS=16;
const MAX_DISPLAY_NAME=2048,MAX_DISPLAY_PATH=8192;
const utf8=new TextEncoder();
const uuid=(s:string)=>typeof s==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s);
function forbidden(c:string){const n=c.codePointAt(0)!;return n<32||(n>=127&&n<=159)||(n>=0xd800&&n<=0xdfff)||n===0x061c||(n>=0x200b&&n<=0x200f)||(n>=0x2028&&n<=0x202e)||(n>=0x2060&&n<=0x206f)||n===0xfeff||n===0xfffd||/\p{Cf}/u.test(c)}
const hasForbidden=(s:string)=>Array.from(s).some(forbidden);
const legalKind=(s:Kind)=>s==='file'||s==='directory'||s==='other';
const legalFilter=(s:KindFilter)=>s==='all'||legalKind(s);
function copyScope(s:Scope):Scope{return{sessionId:s.sessionId,pageEpoch:s.pageEpoch,owner:s.owner,controllerInstance:s.controllerInstance,displayPath:s.displayPath,loadedVersion:s.loadedVersion}}
function sameScope(a:Scope,b:Scope){return a.sessionId===b.sessionId&&a.pageEpoch===b.pageEpoch&&a.owner===b.owner&&a.controllerInstance===b.controllerInstance&&a.displayPath===b.displayPath&&a.loadedVersion===b.loadedVersion}
function stampCopy(s:ViewStamp):ViewStamp{return{scope:copyScope(s.scope),query:s.query,kind:s.kind}}
function sameStamp(a:ViewStamp,b:ViewStamp){return sameScope(a.scope,b.scope)&&a.query===b.query&&a.kind===b.kind}
function validateScope(s:Scope){
 if(!s||!uuid(s.sessionId)||!uuid(s.pageEpoch)||(s.owner!=='main'&&s.owner!=='child')||!uuid(s.controllerInstance)||typeof s.displayPath!=='string'||!s.displayPath.startsWith('/')||s.displayPath.length>MAX_DISPLAY_PATH||!Number.isSafeInteger(s.loadedVersion)||s.loadedVersion<0)throw Error('invalid loaded SFTP scope')
}
// Search display values only: lower case NFC for matching, never for identity.
function folded(s:string){return s.normalize('NFC').toLowerCase()}
type Term={value:string;wild:boolean;points:string[]};
function parseQuery(q:string):{canonical:string;terms:Term[]}{
 if(typeof q!=='string'||q.length>MAX_QUERY_POINTS*2||hasForbidden(q)||q.includes('/')||q.includes('\\')||utf8.encode(q).length>MAX_QUERY_BYTES||Array.from(q).length>MAX_QUERY_POINTS)throw Error('invalid or overlong search');
 const canonical=folded(q).trim().split(/ +/u).filter(Boolean).join(' ');
 if(!canonical)return {canonical:'',terms:[]};
 const words=canonical.split(' ');
 if(words.length>MAX_TERMS||Array.from(canonical).length>MAX_QUERY_POINTS)throw Error('too many search words');
 let wildcards=0;
 const terms=words.map(word=>{
  // Escaping '*' or '?' is intentionally not supported; all other punctuation is literal.
  // This permits searching escaped native display names (e.g. "\\x80") as plain text.
  if(word.includes('\\*')||word.includes('\\?'))throw Error('wildcard escape is not supported');
  const points=Array.from(word);if(points.length>MAX_TERM_POINTS)throw Error('search word too long');
  const w=points.filter(c=>c==='*'||c==='?').length;wildcards+=w;
  // Collapse adjacent stars after counting original input.
  const compact=points.filter((c,i)=>c!=='*'||i===0||points[i-1]!=='*');
  return {value:word,wild:w>0,points:compact};
 });
 if(wildcards>MAX_WILDCARDS)throw Error('too many wildcards');
 return{canonical,terms}
}
// Whole-name wildcard match, no regex construction/backtracking engine. Greedy with one
// latest-star retry point, bounded 512 rows / <=2048 display units / <=64 points per term.
function globMatch(name:string[],pattern:string[]):boolean{
 let i=0,j=0,star=-1,retry=0;
 while(i<name.length){
  if(j<pattern.length&&(pattern[j]==='?'||pattern[j]===name[i]&&pattern[j]!=='*')){i++;j++;continue}
  if(j<pattern.length&&pattern[j]==='*'){star=j++;retry=i;continue}
  if(star>=0){j=star+1;i=++retry;continue}
  return false;
 }
 while(j<pattern.length&&pattern[j]==='*')j++;
 return j===pattern.length
}
function validateRow(r:LoadedRow){
 if(!r||!uuid(r.id)||typeof r.name!=='string'||!r.name.length||r.name.length>MAX_DISPLAY_NAME||!legalKind(r.kind)||!(r.size===null||typeof r.size==='number'&&Number.isFinite(r.size)&&r.size>=0))throw Error('invalid loaded SFTP row');
 // Unsafe raw display controls are never fed back as identity; selection excludes them.
}
function eligible(r:LoadedRow){return(r.kind==='file'||r.kind==='directory')&&!hasForbidden(r.name)&&!r.name.includes('/')&&!r.name.includes('\\')}
export function visibleLoaded(page:LoadedPage,query:string,kind:KindFilter='all'):VisiblePage{
 validateScope(page.scope);
 if(!Array.isArray(page.rows)||page.rows.length>MAX_LOADED_ROWS||typeof page.hasMore!=='boolean'||!legalFilter(kind))throw Error('invalid or over-cap loaded listing');
 const {canonical,terms}=parseQuery(query);
 const seen=new Set<string>(),rows:LoadedRow[]=[],eligibleIds:string[]=[],loadedEligibleIds:string[]=[];
 const kindCounts:Record<Kind,number>={file:0,directory:0,other:0};
 for(const r of page.rows){
  validateRow(r);if(seen.has(r.id))throw Error('duplicate loaded row identity');seen.add(r.id);if(eligible(r))loadedEligibleIds.push(r.id);
  if(kind!=='all'&&r.kind!==kind)continue;
  if(terms.length){const name=folded(r.name),points=terms.some(t=>t.wild)?Array.from(name):[];
   // All words must match. Plain words are substring; wildcard words whole-name.
   if(!terms.every(t=>t.wild?globMatch(points,t.points):name.includes(t.value)))continue
  }
  rows.push({id:r.id,name:r.name,kind:r.kind,size:r.size});kindCounts[r.kind]++;
  if(eligible(r))eligibleIds.push(r.id)
 }
 return{stamp:{scope:copyScope(page.scope),query:canonical,kind},rows,eligibleIds,loadedEligibleIds,loadedCount:page.rows.length,visibleCount:rows.length,hasMore:page.hasMore,kindCounts}
}
function validateView(v:VisiblePage){
 validateScope(v.stamp.scope);if(!legalFilter(v.stamp.kind)||parseQuery(v.stamp.query).canonical!==v.stamp.query||!Array.isArray(v.rows)||!Array.isArray(v.eligibleIds)||!Array.isArray(v.loadedEligibleIds)||!Number.isSafeInteger(v.loadedCount)||v.loadedCount<0||v.loadedCount>MAX_LOADED_ROWS||v.rows.length>v.loadedCount||v.visibleCount!==v.rows.length||typeof v.hasMore!=='boolean')throw Error('invalid visible view');
 const seen=new Set<string>();for(const row of v.rows){validateRow(row);if(seen.has(row.id))throw Error('duplicate visible row');seen.add(row.id)}
 const expected=v.rows.filter(eligible).map(r=>r.id);
 if(v.eligibleIds.length!==expected.length||!expected.every((id,i)=>v.eligibleIds[i]===id)||v.loadedEligibleIds.length>v.loadedCount||new Set(v.loadedEligibleIds).size!==v.loadedEligibleIds.length||v.loadedEligibleIds.some(id=>!uuid(id))||v.eligibleIds.some(id=>!v.loadedEligibleIds.includes(id)))throw Error('invalid eligible row registry');
}
function validSelection(s:Selection){
 if(!s||!Array.isArray(s.ids)||s.ids.length>MAX_LOADED_ROWS||s.ids.some(id=>!uuid(id))||new Set(s.ids).size!==s.ids.length)throw Error('invalid selected row IDs');
 validateScope(s.stamp.scope);if(!legalFilter(s.stamp.kind))throw Error('invalid selection filter');parseQuery(s.stamp.query)
}
export function newSelection(view:VisiblePage):Selection{validateView(view);return{stamp:stampCopy(view.stamp),ids:[]}}
/** Clear on all accepted actor listing versions (matches v53 next/refresh behavior).
 * Same scope filter change intersects visible eligible IDs; no hidden selection remains. */
export function reconcileSelection(view:VisiblePage,prior:Selection|null):Selection{
 validateView(view);if(!prior)return newSelection(view);validSelection(prior);
 if(!sameScope(prior.stamp.scope,view.stamp.scope))return newSelection(view);
 if(prior.ids.some(id=>!view.loadedEligibleIds.includes(id)))throw Error('foreign selected row');
 const selected=new Set(prior.ids);
 if(sameStamp(prior.stamp,view.stamp)&&prior.ids.some(id=>!view.eligibleIds.includes(id)))throw Error('foreign or hidden selected row');
 return{stamp:stampCopy(view.stamp),ids:view.eligibleIds.filter(id=>selected.has(id))}
}
/** Pass the actual current view, and the immutable stamp captured by the event.
 * Never use an old view + old selection after navigation. No action on row click here. */
export function applySelection(current:VisiblePage,state:Selection,eventStamp:ViewStamp,action:SelectionAction):Selection{
 validateView(current);validSelection(state);
 if(!sameStamp(current.stamp,eventStamp)||!sameStamp(current.stamp,state.stamp))throw Error('loaded selection changed');
 const eligibleSet=new Set(current.eligibleIds);
 if(eligibleSet.size!==current.eligibleIds.length||current.eligibleIds.length>MAX_LOADED_ROWS||state.ids.some(id=>!eligibleSet.has(id)))throw Error('foreign or stale selected row');
 const selected=new Set(state.ids);
 switch(action.kind){
 case 'toggle':if(!eligibleSet.has(action.id))throw Error('row is not visible and eligible');selected.has(action.id)?selected.delete(action.id):selected.add(action.id);break;
 case 'range':{const a=current.eligibleIds.indexOf(action.from),b=current.eligibleIds.indexOf(action.to);if(a<0||b<0)throw Error('range endpoint is not visible and eligible');for(const id of current.eligibleIds.slice(Math.min(a,b),Math.max(a,b)+1))selected.add(id);break;}
 case 'replace':{if(action.ids.length>MAX_LOADED_ROWS||new Set(action.ids).size!==action.ids.length||action.ids.some(id=>!eligibleSet.has(id)))throw Error('invalid visible selection');const ids=new Set(action.ids);return{stamp:stampCopy(current.stamp),ids:current.eligibleIds.filter(id=>ids.has(id))}}
 case 'all-visible':return{stamp:stampCopy(current.stamp),ids:[...current.eligibleIds]};
 case 'invert-visible':return{stamp:stampCopy(current.stamp),ids:current.eligibleIds.filter(id=>!selected.has(id))};
 case 'clear':return newSelection(current);
 default:throw Error('unsupported selection action')
 }
 return{stamp:stampCopy(current.stamp),ids:current.eligibleIds.filter(id=>selected.has(id))}
}
/** Pure summary, never returns a command payload or path-based identity. */
export function selectionCounts(current:VisiblePage,state:Selection){
 validateView(current);validSelection(state);if(!sameStamp(current.stamp,state.stamp))throw Error('stale selection');
 const chosen=new Set(state.ids);if(state.ids.some(id=>!current.eligibleIds.includes(id)))throw Error('foreign selected row');
 let files=0,directories=0;for(const r of current.rows)if(chosen.has(r.id)){if(r.kind==='file')files++;else if(r.kind==='directory')directories++}
 return {selected:chosen.size,files,directories,visible:current.visibleCount,loaded:current.loadedCount,hasMore:current.hasMore}
}
