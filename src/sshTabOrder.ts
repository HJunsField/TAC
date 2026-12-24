import {sameOrder,type CloseTarget} from './tabClosePolicy.ts';
export type OrderSnapshot={rows:readonly CloseTarget[];layout:string};
export type ReorderSide='before'|'after';
function eligible(t:CloseTarget|undefined){
 if(!t||t.kind!=='ssh'||t.state!=='live'||t.liveCount!==1||t.retainedCount!==0||t.blocked||t.key!=='ssh:'+t.id)return false;
 try{const n=JSON.parse(t.identity);return n.id===t.id&&n.leaseEpoch===t.instance&&n.owned===true&&n.kind==='active'&&n.approvalId===null&&n.closing===false}catch{return false}
}
export function proposeSshOrder(start:OrderSnapshot,current:OrderSnapshot,source:string,target:string,side:ReorderSide):string[]|null{
 if(source===target||!['before','after'].includes(side)||start.layout!==current.layout||!sameOrder(start.rows,current.rows))return null;
 const keys=current.rows.map(x=>x.key);if(new Set(keys).size!==keys.length)return null;
 const ssh=current.rows.filter(x=>x.kind==='ssh');if(!eligible(ssh.find(x=>x.id===source))||!eligible(ssh.find(x=>x.id===target)))return null;
 const old=ssh.map(x=>x.id),proposed=old.filter(x=>x!==source);const i=proposed.indexOf(target);if(i<0)return null;
 proposed.splice(i+(side==='after'?1:0),0,source);
 return proposed.every((id,j)=>id===old[j])?null:proposed;
}