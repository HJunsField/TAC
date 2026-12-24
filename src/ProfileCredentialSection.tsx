import React,{useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import type {Profile} from './types';
import {errorText} from './types';
type Mode='delete'|'cleanup';
// Password stays in an uncontrolled DOM input and is consumed only by the
// explicit enclosing profile Save. Credential removal has a separate confirmed
// contextual action, never an inferred consequence of leaving the field blank.
export default function ProfileCredentialSection({profile,revision,onChanged,supported,parentBusy,onBusy}:{profile:Profile;revision:number;onChanged:()=>Promise<void>;supported:boolean;parentBusy:boolean;onBusy:(busy:boolean)=>void}){
 const review=import.meta.env.VITE_TAC_REVIEW==='1';
 const [menu,setMenu]=useState(false),[mode,setMode]=useState<Mode|null>(null),[busy,setBusy]=useState(false),[error,setError]=useState('');const field=useRef<HTMLInputElement>(null),gate=useRef(false),root=useRef<HTMLDivElement>(null);
 const state=profile.credentialState??'none',saved=state==='ready',uncertain=state==='pending',cleanup=state==='cleanup_pending'||state==='delete_pending',available=supported||review,editable=available&&!uncertain&&!cleanup&&!mode&&!busy&&!parentBusy,canManage=!!profile.id&&available&&!uncertain&&(saved||cleanup)&&!parentBusy&&!busy;
 function clear(){if(field.current)field.current.value=''}
 function choose(next:Mode|null){clear();setMenu(false);setMode(next);setError('')}
 async function apply(){if(!profile.id||busy||parentBusy||gate.current||uncertain||!available||!mode)return;gate.current=true;setBusy(true);onBusy(true);setError('');clear();
 try{const form=root.current?.closest('form'),formData=form?new FormData(form):null;if(!formData||String(formData.get('host'))!==profile.host||Number(formData.get('port'))!==profile.port||String(formData.get('username'))!==profile.username)throw Error('프로필 접속 정보를 먼저 저장하세요.');
 await invoke('profile_credential_delete',{req:{profile_id:profile.id,expected_revision:revision,confirmed:true,...(mode==='cleanup'?{cleanup_only:true}:{})}});choose(null)
 }catch(e){setError(errorText(e))}finally{try{await onChanged()}catch(e){setError(errorText(e))}setBusy(false);onBusy(false);gate.current=false}}
 function menuAt(e:React.MouseEvent){if(!canManage)return;e.preventDefault();setMenu(v=>!v);setMode(null)}
 return <div className="profile-credential-section profile-credential-inline" data-state={state} ref={root}><label onContextMenu={menuAt}>저장할 비밀번호<input ref={field} type="password" className="new-profile-password" disabled={!available||busy||parentBusy} readOnly={review||!editable} aria-label="저장할 비밀번호" aria-haspopup={canManage?'menu':undefined} autoComplete="new-password" maxLength={2048} title={review?'검토용: 클릭으로 예시 입력, Delete로 비우기':!available?'이 환경에서 안전한 저장소를 사용할 수 없습니다.':canManage?'이 PC의 Windows 계정에 저장 · 우클릭으로 기존 비밀번호 관리':'입력 후 이 PC의 Windows 계정에 저장 · 공용 PC에서는 비워두세요'} onClick={()=>{if(review&&editable&&field.current&&!field.current.value)field.current.value='tac-generated-example-v78'}} onKeyDown={e=>{if(e.key==='ContextMenu'||e.shiftKey&&e.key==='F10'){if(canManage){e.preventDefault();setMenu(v=>!v);setMode(null)}return}if(review&&(e.key==='Delete'||e.key==='Backspace')){e.preventDefault();clear()}else if(review&&e.key===' '&&editable&&field.current){e.preventDefault();field.current.value='tac-generated-example-v78'}}} placeholder={review?'검토용 실제 저장 안 함':!supported?'저장 지원 안 됨':uncertain?'상태 확인 필요':cleanup?'정리 필요':saved?'미입력 시 유지':'선택 사항'}/></label>
 {menu&&canManage&&<div className="credential-context-row" role="menu" aria-label="비밀번호 관리">{cleanup&&<button type="button" role="menuitem" className="light-btn vault-choose-cleanup" onClick={()=>choose('cleanup')}>정리 재시도</button>}<button type="button" role="menuitem" className="light-btn vault-choose-delete" onClick={()=>choose('delete')}>비밀번호 삭제</button><button type="button" role="menuitem" className="light-btn" onClick={()=>setMenu(false)}>닫기</button></div>}
 {mode&&<div className="credential-context-row" role="alertdialog" aria-label="비밀번호 관리 확인"><span>{mode==='cleanup'?'저장소 정리를 재시도할까요?':'저장된 비밀번호를 삭제할까요?'}</span><button type="button" className="light-btn" disabled={busy||parentBusy} onClick={()=>choose(null)}>취소</button><button type="button" className="light-btn profile-vault-apply" disabled={busy||parentBusy} onClick={()=>void apply()}>{mode==='cleanup'?'정리 확인':'삭제 확인'}</button></div>}
 {uncertain&&<p role="alert" className="vault-error">저장 상태 확인 필요</p>}{error&&<p role="alert" className="vault-error">{error}</p>}</div>
}

