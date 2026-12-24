import {useState} from 'react';
import type {Catalog,OrgAction} from './profileCatalog';
import {metaOf} from './profileCatalog';
import {errorText,type Profile} from './types';
import SftpProfileDraft from './SftpProfileDraft';
export default function ProfileMetadataDialog({catalog,profile,busy,onApply,onClose}:{catalog:Catalog;profile:Profile;busy:boolean;onApply:(a:OrgAction,r?:number)=>Promise<void>;onClose:()=>void}){
 const [tab,setTab]=useState<'sftp'|'tags'>('sftp'),[tags,setTags]=useState(metaOf(catalog,profile.id)?.tags.join(', ')??''),[revision]=useState(catalog.revision),[err,setErr]=useState('');
 async function apply(a:OrgAction,r=revision){setErr('');try{await onApply(a,r);onClose()}catch(e){setErr(errorText(e))}}
 return <div className="modal tree-dialog" onKeyDown={e=>{if(e.key==='Escape'&&!busy)onClose()}}><div className="connect tree-dialog-panel" role="dialog" aria-modal="true" aria-label="프로필 추가 속성"><div className="modal-head"><b>{profile.name} · 추가 속성</b><button type="button" className="icon" disabled={busy} onClick={onClose} aria-label="닫기">×</button></div><div className="row"><button className={tab==='sftp'?'primary':'light-btn'} onClick={()=>setTab('sftp')}>SFTP 설정</button><button className={tab==='tags'?'primary':'light-btn'} onClick={()=>setTab('tags')}>태그</button></div>
 {tab==='sftp'?<SftpProfileDraft profile={profile} revision={revision} busy={busy} onCancel={onClose} onApply={(a,r)=>void apply(a,r)}/>:<form onSubmit={e=>{e.preventDefault();if(profile.id)void apply({kind:'setTags',profileId:profile.id,tags:tags.split(',').map(v=>v.trim()).filter(Boolean)})}}><label>태그 (쉼표 구분)<input maxLength={200} value={tags} onChange={e=>setTags(e.target.value)}/></label><button type="submit" className="primary" disabled={busy}>저장</button></form>}{err&&<p role="alert" className="manager-error">{err}</p>}
 </div></div>
}
