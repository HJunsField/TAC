import {useState,useId} from 'react';
import type {Profile} from './types';
import type {OrgAction} from './profileCatalog';
import {duplicateName} from './profileRecent';
export default function ProfileDuplicateDraft({source,revision,busy,onApply,onCancel}:{source:Profile;revision:number;busy:boolean;onApply:(action:OrgAction,revision:number)=>void;onCancel:()=>void}){
    const title=useId();
    const [name,setName]=useState(duplicateName(source.name)),[host,setHost]=useState(source.host),[port,setPort]=useState(String(source.port)),[username,setUsername]=useState(source.username),[confirmed,setConfirmed]=useState(false);
    const dest={host:host.trim(),port:Number(port),username};
    const valid=Boolean(source.id&&name.trim()&&dest.host&&dest.username&&Number.isInteger(dest.port)&&dest.port>=1&&dest.port<=65535&&confirmed);
    return <form className="scope-settings-form profile-duplicate-draft" aria-labelledby={title} onSubmit={e=>{e.preventDefault();if(valid&&!busy)onApply({kind:'duplicateProfile',sourceProfileId:source.id!,name:name.trim(),...dest},revision)}}>
      <b id={title}>저장 프로필 복제</b>
      <p className="muted">폴더·태그·즐겨찾기와 연결 설정을 복제합니다. 상속 설정은 상속 상태를 유지합니다. 비밀번호, 키, 최근 연결 기록은 복제하지 않으며 연결도 자동으로 열지 않습니다.</p>
      <label>새 이름<input className="profile-duplicate-name" value={name} maxLength={80} onChange={e=>{setName(e.target.value);setConfirmed(false)}} required/></label>
      <div className="pair"><label>호스트<input className="profile-duplicate-host" value={host} maxLength={253} onChange={e=>{setHost(e.target.value);setConfirmed(false)}} required/></label><label>포트<input type="number" className="profile-duplicate-port" value={port} min={1} max={65535} onChange={e=>{setPort(e.target.value);setConfirmed(false)}} required/></label></div>
      <label>사용자<input className="profile-duplicate-user" value={username} maxLength={128} onChange={e=>{setUsername(e.target.value);setConfirmed(false)}} required/></label>
      <label className="check"><input type="checkbox" checked={confirmed} disabled={busy} onChange={e=>setConfirmed(e.target.checked)}/> 별도 저장 프로필을 만들 대상을 확인했습니다.</label>
      <div className="actions"><button type="button" className="light-btn" disabled={busy} onClick={onCancel}>취소</button><button type="submit" className="primary profile-duplicate-save" disabled={busy||!valid}>복제 저장</button></div>
    </form>
}
