import type {CloseTarget} from './tabClosePolicy';
export type SftpOwnerProof={sessionId:string;status:string;leaseEpoch?:string;profileRef?:string|null};
export const sftpPane=(profileRef:string)=>'sftp:'+profileRef;
export const paneTabKey=(id:string)=>id.startsWith('sftp:')?id:'ssh:'+id;
export function paneEligible(id:string,rows:readonly CloseTarget[],sftp:readonly SftpOwnerProof[]):boolean{
 const key=paneTabKey(id),r=rows.find(x=>x.key===key);
 if(!r||r.state!=='live'||r.liveCount!==1||r.retainedCount!==0||rows.filter(x=>x.key===key).length!==1)return false;
 try{
  if(r.kind==='ssh'&&!id.startsWith('sftp:')){const n=JSON.parse(r.identity);return !r.blocked&&n.id===id&&n.leaseEpoch===r.instance&&n.owned===true&&n.kind==='active'&&!n.closing&&n.approvalId===null}
  if(r.kind!=='sftp'||id!==sftpPane(r.id)||r.blocked&&r.blocked!=='전송 진행 중')return false;
  const p=JSON.parse(r.identity);if(!Array.isArray(p)||p.length!==6||typeof p[0]!=='string'||p[1]!==true||p[2]!==null||p[3]!==false||typeof p[4]!=='string'||p[5]!==null&&typeof p[5]!=='string')return false;
  const exact=sftp.filter(v=>v.sessionId===p[0]);return exact.length===1&&exact[0].status==='active'&&typeof exact[0].leaseEpoch==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(exact[0].leaseEpoch)&&(!p[5]||p[5]===exact[0].leaseEpoch);
 }catch{return false}
}
