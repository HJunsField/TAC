// A05 tab close scopes, immutable review and fail-closed target checks.
// No transport, DOM, native IPC or automatic session close.
export type TabKind='ssh'|'sftp'|'serial';
export type Scope='current'|'others'|'right'|'all';
export type Mode='retained-only'|'end-retain'|'end-close';
export type CloseTarget={key:string;kind:TabKind;id:string;instance:string;identity:string;title:string;state:'live'|'retained'|'mixed';liveCount:number;retainedCount:number;blocked:string|null};
export type ClosePlan={scope:Scope;anchor:string;rows:CloseTarget[];before:CloseTarget[]};
function valid(t:CloseTarget){return !!t.key&&!!t.id&&!!t.instance&&typeof t.identity==='string'&&Number.isInteger(t.liveCount)&&Number.isInteger(t.retainedCount)&&t.liveCount>=0&&t.retainedCount>=0&&((t.state==='live'&&t.liveCount>0&&t.retainedCount===0)||(t.state==='retained'&&t.liveCount===0)||(t.state==='mixed'&&t.liveCount>0&&t.retainedCount>0))}
export function closePlan(order:readonly CloseTarget[],anchor:string,scope:Scope):ClosePlan|null{
 if(!order.length||new Set(order.map(x=>x.key)).size!==order.length||order.some(x=>!valid(x)))return null;
 const i=order.findIndex(x=>x.key===anchor);if(i<0)return null;
 const rows=order.filter((x,j)=>scope==='all'||scope==='current'&&j===i||scope==='others'&&j!==i||scope==='right'&&j>i).map(t=>({...t}));
 return rows.length?{scope,anchor,rows,before:order.map(t=>({...t}))}:null;
}
export function sameTarget(a:CloseTarget,b:CloseTarget|undefined):boolean{
 return !!b&&a.key===b.key&&a.kind===b.kind&&a.id===b.id&&a.instance===b.instance&&a.identity===b.identity&&a.state===b.state&&a.liveCount===b.liveCount&&a.retainedCount===b.retainedCount&&a.blocked===b.blocked;
}
export function sameOrder(a:readonly CloseTarget[],b:readonly CloseTarget[]):boolean{return a.length===b.length&&a.every((t,i)=>sameTarget(t,b[i]))}
export function selectClose(plan:ClosePlan,keys:readonly string[],mode:Mode,current:readonly CloseTarget[]):CloseTarget[]|null{
 const set=new Set(keys);
 if(!sameOrder(plan.before,current)||set.size!==keys.length||keys.length===0||new Set(current.map(x=>x.key)).size!==current.length)return null;
 if(keys.some(k=>!plan.rows.some(x=>x.key===k)))return null;
 const selected=plan.rows.filter(x=>set.has(x.key));
 if(selected.some(x=>!!x.blocked||!sameTarget(x,current.find(t=>t.key===x.key))))return null;
 if(mode==='end-retain'&&selected.some(x=>x.liveCount===0)||mode==='retained-only'&&selected.some(x=>x.liveCount!==0))return null;
 return selected.map(x=>({...x}));
}

export type CloseReceipt={key:string;instance:string;identity:string;confirmed:boolean;removed:boolean;ended:number;reason?:string};
export type CloseController={target:CloseTarget;perform:(expected:CloseTarget,mode:Mode)=>Promise<CloseReceipt>};
export type RegisterClose=(key:string,controller:CloseController|null,instance:string)=>void;
