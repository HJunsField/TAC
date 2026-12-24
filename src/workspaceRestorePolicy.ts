// Pure metadata-only workspace restore draft. No IPC, actor connection, live tab mutation,
// auth, command, clipboard, history, path, window launch or persistent session IDs.
import {splitGridAllowed,type PaneNode} from './splitLayout.ts';
export type WorkspaceNode={kind:'leaf';profileId:string}|{kind:'branch';direction:'row'|'column';ratioBasisPoints:number;first:WorkspaceNode;second:WorkspaceNode};
export type Layout={kind:'tabbed'}|{kind:'split';direction:'row'|'column';firstProfileId:string;secondProfileId:string;ratioBasisPoints:number}|{kind:'multiSplit';layoutVersion:2;tree:WorkspaceNode};
export type Snapshot={profileRevision:number;entries:{profileId:string;label:string}[];activeProfileId:string|null;layout:Layout};
export type Preview={workspaceRevision:number;currentProfileRevision:number;id:string;generation:string;name:string;snapshot:Snapshot;canRestore:boolean;blockedReason:string|null};
export type ViewFact={key:string;instance:string;kind:'ssh'|'sftp'|'serial';savedProfileId:string|null;state:string;owner:'main'|'child'|'unknown';detached:boolean;primary:boolean};
export type Context={workspaceRevision:number;profileRevision:number;views:ViewFact[];activeKey:string|null;splitKeys:string[]};
type Binding={profileId:string;viewKey:string;instance:string};
export type Draft={preview:Preview;selectedIds:string[];baseline:{key:string;instance:string}[];bindings:Binding[];pending:{profileId:string;requestId:string}|null};
export type LayoutProposal={order:string[];activeKey:string|null;split:null|{ids:[string,string];direction:'row'|'column';ratio:number};leaveExistingSplit:boolean;splitUnavailable:boolean;multiSplit?:{tree:PaneNode}};
const uuid=(s:string)=>typeof s==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s);
const revision=(n:number)=>Number.isSafeInteger(n)&&n>=0;
const key=(s:string)=>typeof s==='string'&&s.length>0&&s.length<=256&&!/[\u0000-\u001f\u007f]/.test(s);
const copy=<T>(v:T):T=>structuredClone(v);
/** Exact versioned tree validation, no actor IDs or endpoint metadata. */
export function workspaceLeaves(tree:WorkspaceNode,allowed?:Set<string>):string[]|null{const ids:string[]=[];function walk(n:WorkspaceNode,d:number):boolean{if(!n||d>7)return false;const keys=Object.keys(n).sort().join(',');if(n.kind==='leaf'){if(keys!=='kind,profileId'||!uuid(n.profileId)||ids.includes(n.profileId)||allowed&&!allowed.has(n.profileId)||ids.length>=8)return false;ids.push(n.profileId);return true}return n.kind==='branch'&&keys==='direction,first,kind,ratioBasisPoints,second'&&(n.direction==='row'||n.direction==='column')&&Number.isInteger(n.ratioBasisPoints)&&n.ratioBasisPoints>=2200&&n.ratioBasisPoints<=7800&&walk(n.first,d+1)&&walk(n.second,d+1)}return walk(tree,0)&&ids.length>=3?ids:null}
function validPreview(p:Preview){
 if(!p.canRestore||p.blockedReason!==null||!uuid(p.id)||!uuid(p.generation)||!revision(p.workspaceRevision)||!revision(p.currentProfileRevision)||p.currentProfileRevision!==p.snapshot.profileRevision||p.snapshot.entries.length<1||p.snapshot.entries.length>8)return false;
 const ids=p.snapshot.entries.map(e=>e.profileId);if(ids.some(id=>!uuid(id))||new Set(ids).size!==ids.length||p.snapshot.entries.some(e=>!key(e.label)))return false;
 const active=p.snapshot.activeProfileId;if(active!==null&&!ids.includes(active))return false;
 const l=p.snapshot.layout;if(l.kind==='tabbed')return true;
 if(l.kind==='multiSplit'){const leaves=l.layoutVersion===2?workspaceLeaves(l.tree,new Set(ids)):null;return !!leaves&&splitGridAllowed(l.tree)&&active!==null&&leaves.includes(active)}
 return l.kind==='split'&&(l.direction==='row'||l.direction==='column')&&l.firstProfileId!==l.secondProfileId&&ids.includes(l.firstProfileId)&&ids.includes(l.secondProfileId)&&Number.isInteger(l.ratioBasisPoints)&&l.ratioBasisPoints>=2200&&l.ratioBasisPoints<=7800&&(active===l.firstProfileId||active===l.secondProfileId)
}
function validContext(c:Context){
 if(!revision(c.workspaceRevision)||!revision(c.profileRevision)||!Array.isArray(c.views)||c.views.length>32||!Array.isArray(c.splitKeys)||(c.splitKeys.length===1||c.splitKeys.length>8))return false;
 if(c.views.some(v=>!key(v.key)||!key(v.instance)||!['ssh','sftp','serial'].includes(v.kind)||!['main','child','unknown'].includes(v.owner)))return false;
 const keys=c.views.map(v=>v.key),instances=c.views.map(v=>v.instance);
 return new Set(keys).size===keys.length&&new Set(instances).size===instances.length&&(c.activeKey===null||keys.includes(c.activeKey))&&new Set(c.splitKeys).size===c.splitKeys.length&&c.splitKeys.every(v=>keys.includes(v))
}
function current(d:Draft,c:Context){
 return validPreview(d.preview)&&validContext(c)&&d.preview.workspaceRevision===c.workspaceRevision&&d.preview.currentProfileRevision===c.profileRevision&&
 d.baseline.every(b=>c.views.some(v=>v.key===b.key&&v.instance===b.instance))&&
 c.views.filter(v=>d.baseline.some(b=>b.key===v.key)).map(v=>v.key).join('\0')===d.baseline.map(b=>b.key).join('\0')
}
export function stageRestore(preview:Preview,context:Context,selectedIds:string[],confirmed:boolean):Draft|null{
 if(confirmed!==true||!validPreview(preview)||!validContext(context)||preview.workspaceRevision!==context.workspaceRevision||preview.currentProfileRevision!==context.profileRevision||!Array.isArray(selectedIds)||!selectedIds.length||selectedIds.length>8||new Set(selectedIds).size!==selectedIds.length||selectedIds.some(id=>!preview.snapshot.entries.some(e=>e.profileId===id)))return null;
 if(preview.snapshot.layout.kind==='multiSplit'&&!workspaceLeaves(preview.snapshot.layout.tree)?.every(id=>selectedIds.includes(id)))return null;
 return{preview:copy(preview),selectedIds:preview.snapshot.entries.filter(e=>selectedIds.includes(e.profileId)).map(e=>e.profileId),baseline:context.views.map(v=>({key:v.key,instance:v.instance})),bindings:[],pending:null}
}
/** A caller may show the ordinary single saved-profile connection form only after this
 * explicit user action. Returned draft is not a connect request. Never run in a loop. */
export function beginManualRestoreEntry(draft:Draft,context:Context,profileId:string,requestId:string,userClicked:boolean):Draft|null{
 if(userClicked!==true||!current(draft,context)||draft.pending||!key(requestId)||!draft.selectedIds.includes(profileId)||draft.bindings.some(b=>b.profileId===profileId))return null;
 // Existing matching views never become implicit restore bindings; user may cancel draft.
 if(context.views.some(v=>v.kind==='ssh'&&v.savedProfileId===profileId))return null;
 return{...copy(draft),pending:{profileId,requestId}}
}
export function cancelManualRestoreEntry(draft:Draft,requestId:string):Draft{
 return draft.pending?.requestId===requestId?{...copy(draft),pending:null}:draft
}
/** Receipt must be derived from actual successful, individually user-confirmed native
 * primary connection and mounted owned tab. Never infer from endpoint display text. */
export function bindManualRestoreEntry(draft:Draft,context:Context,receipt:{requestId:string;profileId:string;viewKey:string;instance:string;existing:boolean;manuallyConfirmed:boolean}):Draft|null{
 if(!current(draft,context)||!draft.pending||draft.pending.requestId!==receipt.requestId||draft.pending.profileId!==receipt.profileId||receipt.manuallyConfirmed!==true||receipt.existing!==false||draft.baseline.some(b=>b.key===receipt.viewKey||b.instance===receipt.instance)||draft.bindings.some(b=>b.viewKey===receipt.viewKey||b.instance===receipt.instance))return null;
 const v=context.views.find(v=>v.key===receipt.viewKey&&v.instance===receipt.instance);
 if(!v||v.kind!=='ssh'||v.savedProfileId!==receipt.profileId||v.state!=='active'||v.owner!=='main'||v.detached||!v.primary)return null;
 return{...copy(draft),pending:null,bindings:[...draft.bindings,{profileId:receipt.profileId,viewKey:receipt.viewKey,instance:receipt.instance}]}
}
/** Layout proposal only; no mutation here. Revalidate native preview and exact current
 * views immediately before a separate explicit UI layout action. Existing views retain order. */
export function proposeRestoredLayout(draft:Draft,context:Context,confirmed:boolean,allowTabbedFallback=false):LayoutProposal|null{
 if(confirmed!==true||!current(draft,context)||draft.pending||draft.bindings.length!==draft.selectedIds.length)return null;
 const byProfile=new Map(draft.bindings.map(b=>[b.profileId,b]));
 if(byProfile.size!==draft.selectedIds.length||draft.selectedIds.some(id=>!byProfile.has(id)))return null;
 for(const b of draft.bindings){const v=context.views.find(v=>v.key===b.viewKey&&v.instance===b.instance);
  if(!v||v.kind!=='ssh'||v.savedProfileId!==b.profileId||v.state!=='active'||v.owner!=='main'||v.detached||!v.primary||draft.baseline.some(x=>x.key===b.viewKey||x.instance===b.instance))return null;
 }
 const chosen= new Set(draft.bindings.map(b=>b.viewKey)),desired=draft.selectedIds.map(id=>byProfile.get(id)!.viewKey);
 let index=0;const order=context.views.map(v=>chosen.has(v.key)?desired[index++]:v.key);
 // Never alter/reassign an existing split. If selected split members missing, require
 // explicit tabbed fallback; if split is already active, first tranche blocks split restore.
 const l=draft.preview.snapshot.layout;let split:LayoutProposal['split']=null,splitUnavailable=false,multiSplit:LayoutProposal['multiSplit'];
 if(l.kind==='split'){
  const a=byProfile.get(l.firstProfileId),b=byProfile.get(l.secondProfileId);
  if(!a||!b||context.splitKeys.length){splitUnavailable=true;if(!allowTabbedFallback)return null;}
  else split={ids:[a.viewKey,b.viewKey],direction:l.direction,ratio:l.ratioBasisPoints/10000}
 }else if(l.kind==='multiSplit'){const leaves=workspaceLeaves(l.tree);if(!leaves||context.splitKeys.length||leaves.some(id=>!byProfile.has(id)))return null;const map=(n:WorkspaceNode):PaneNode=>n.kind==='leaf'?{kind:'leaf',id:byProfile.get(n.profileId)!.viewKey}:{kind:'branch',direction:n.direction,ratio:n.ratioBasisPoints/10000,first:map(n.first),second:map(n.second)};multiSplit={tree:map(l.tree)}}
 const selectedActive=draft.preview.snapshot.activeProfileId;const active=selectedActive?byProfile.get(selectedActive)?.viewKey:undefined;
 return{order,activeKey:context.splitKeys.length>0?context.activeKey:active??context.activeKey,split,leaveExistingSplit:context.splitKeys.length>0,splitUnavailable,...(multiSplit?{multiSplit}:{})}
}
