import {useEffect,useState} from 'react';
import type {Catalog,OrgAction} from './profileCatalog';
import {metaOf,profileColorLabels,type ProfileColor} from './profileCatalog';
import {errorText,type Profile} from './types';
export function InlineTags({catalog,profile,revision,busy,onApply,onDirty}:{catalog:Catalog;profile:Profile;revision:number;busy:boolean;onApply:(a:OrgAction,r:number)=>Promise<Profile>;onDirty:(v:boolean)=>void}){
 const original=metaOf(catalog,profile.id)?.tags.join(', ')??'';
 const [text,setText]=useState(original),[error,setError]=useState('');
 const dirty=text!==original;
 useEffect(()=>onDirty(dirty),[dirty,onDirty]);
 return <div className="inline-tags"><label>태그<input value={text} maxLength={200} onChange={e=>{setText(e.target.value);setError('')}}/></label><div className="row">{dirty&&<button className="light-btn" type="button" disabled={busy} onClick={()=>setText(original)}>취소</button>}<button type="button" className="light-btn tags-inline-save" disabled={!dirty||busy} onClick={async()=>{if(!profile.id)return;setError('');try{await onApply({kind:'setTags',profileId:profile.id,tags:text.split(',').map(v=>v.trim()).filter(Boolean)},revision)}catch(e){setError(errorText(e))}}}>저장</button></div>{error&&<span role="alert" className="manager-error">{error}</span>}</div>
}
export function InlineAnnotation({catalog,profile,revision,busy,onApply,onDirty}:{catalog:Catalog;profile:Profile;revision:number;busy:boolean;onApply:(a:OrgAction,r:number)=>Promise<Profile>;onDirty:(v:boolean)=>void}){
 const meta=metaOf(catalog,profile.id),originalNote=meta?.note??'',originalColor=meta?.color??null;
 const [note,setNote]=useState(originalNote),[color,setColor]=useState<ProfileColor|null>(originalColor),[error,setError]=useState('');
 const dirty=note!==originalNote||color!==originalColor;
 useEffect(()=>onDirty(dirty),[dirty,onDirty]);
 const valid=Array.from(note.trim()).length<=240&&!/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(note);
 return <div className="profile-inline-annotation"><div className="pair"><label>메모<input className="profile-note" value={note} maxLength={480} onChange={e=>{setNote(e.target.value);setError('')}}/></label><label>색상<select className="profile-color" value={color??''} onChange={e=>{const v=e.target.value;setColor(v&&Object.hasOwn(profileColorLabels,v)?v as ProfileColor:null);setError('')}}><option value="">없음</option>{Object.entries(profileColorLabels).map(([v,label])=><option key={v} value={v}>{label}</option>)}</select></label></div>{dirty&&<div className="actions"><button type="button" className="light-btn annotation-cancel" disabled={busy} onClick={()=>{setNote(originalNote);setColor(originalColor);setError('')}}>취소</button><button type="button" className="light-btn annotation-save" disabled={!valid||busy} onClick={async()=>{if(!profile.id)return;try{await onApply({kind:'setAnnotation',profileId:profile.id,note:note.trim(),color},revision);setError('')}catch(e){setError(errorText(e))}}}>저장</button></div>}{error&&<span role="alert" className="manager-error">{error}</span>}</div>
}
export function readSftpOverride(data:FormData,profile:Profile):{host:string;port:number;username:string}|null|undefined{
 if(!profile.id)return undefined;
 if(data.get('sftp_reset')){if(!profile.sftp)throw Error('초기화할 SFTP 설정이 없습니다.');return null}
 const h=data.get('sftp_host'),p=data.get('sftp_port'),u=data.get('sftp_username');if(h===null||p===null||u===null)return undefined;
 const host=String(h).trim(),port=Number(p),username=String(u),old=profile.sftp??profile;
 if(host===old.host&&port===old.port&&username===old.username)return undefined;
 if(!host||!username.trim()||!Number.isInteger(port)||port<1||port>65535)throw Error('SFTP 호스트, 포트, 사용자 정보를 확인하세요.');
 return {host,port,username}
}
export function InlineSftp({profile,busy,onDirty,initialOpen=false}:{profile:Profile;busy:boolean;onDirty:(v:boolean)=>void;initialOpen?:boolean}){
 const [open,setOpen]=useState(initialOpen);const initial=profile.sftp??profile;const [host,setHost]=useState(initial.host),[port,setPort]=useState(String(initial.port)),[username,setUsername]=useState(initial.username),[reset,setReset]=useState(false);
 const dirty=reset||host.trim()!==initial.host||port!==String(initial.port)||username!==initial.username;useEffect(()=>onDirty(dirty),[dirty,onDirty]);
 return <details className="profile-inline-sftp" open={open} onToggle={e=>setOpen(e.currentTarget.open)}><summary>SFTP 설정</summary><div className="inline-sftp-body"><div className="pair"><label>호스트<input name="sftp_host" className="sftp-inline-host" value={host} maxLength={253} disabled={busy||reset} required onChange={e=>setHost(e.target.value)}/></label><label>포트<input name="sftp_port" className="sftp-inline-port" type="number" min={1} max={65535} step={1} value={port} disabled={busy||reset} required onChange={e=>setPort(e.target.value)}/></label></div><label>사용자<input name="sftp_username" className="sftp-inline-user" value={username} maxLength={128} disabled={busy||reset} required onChange={e=>setUsername(e.target.value)}/></label><label className="check"><input type="checkbox" name="sftp_reset" className="sftp-profile-reset" checked={reset} disabled={busy||!profile.sftp} onChange={e=>setReset(e.target.checked)}/>초기화</label>{reset&&<p className="muted sftp-reset-notice">저장 시 SFTP 설정과 저장 위치·북마크가 초기화됩니다.</p>}</div></details>
}
