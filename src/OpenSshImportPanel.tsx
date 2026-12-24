import React,{useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText} from './types';
import {selectedImport,type ImportPreview} from './opensshImportSelection';
import './openSshImport.css';
const reasonLabel:Record<string,string>={
 'invalid-control':'제어 문자', 'unsupported-global-matching-or-include':'조건·외부 참조 미지원',
 'unsupported-host-pattern-or-alias':'패턴·복수 이름 미지원','unsupported-global-directive':'전역 설정 미지원',
 'duplicate-hostname':'호스트 중복','invalid-literal-hostname':'호스트 오류','duplicate-user':'사용자 중복',
 'invalid-literal-user':'사용자 오류','duplicate-port':'포트 중복','invalid-literal-port':'포트 오류',
 'unsupported-block-directive':'지원하지 않는 설정','no-literal-host-block':'세션 없음','duplicate-host-alias':'세션 이름 중복',
 'missing-explicit-hostname-user-or-port':'HostName·User·Port 필요','native-profile-validation-rejected':'세션 값 오류',
 'duplicate-normalized-endpoint':'연결 정보 중복','existing-endpoint-preserved':'기존 연결 유지','existing-profile-name-preserved':'기존 이름 유지',
 'profile-capacity-reached':'저장 한도','unsupported-inline-comment':'모호한 주석 구문'
};
export default function OpenSshImportPanel({revision,busy,onCommitBusy,onImported,onCancel}:{revision:number;busy:boolean;onCommitBusy:(v:boolean)=>void;onImported:()=>Promise<void>;onCancel:()=>void}){
 const input=useRef<HTMLTextAreaElement>(null),alive=useRef(true),token=useRef<string|null>(null);
 const [preview,setPreview]=useState<ImportPreview|null>(null),[selected,setSelected]=useState<string[]>([]),[confirmed,setConfirmed]=useState(false),[running,setRunning]=useState(false),[error,setError]=useState(''),[result,setResult]=useState<number|null>(null);
 function discard(t:string|null){if(t)void invoke('openssh_import_discard',{token:t}).catch(()=>{})}
 useEffect(()=>{alive.current=true;return()=>{alive.current=false;discard(token.current);token.current=null}},[]);
 function reset(){discard(token.current);token.current=null;setPreview(null);setSelected([]);setConfirmed(false);setError('');setResult(null)}
 async function review(e:React.FormEvent){e.preventDefault();if(running||busy)return;const raw=input.current?.value??'';if(input.current)input.current.value='';reset();if(!raw.trim()||new TextEncoder().encode(raw).length>32768){setError('32 KiB 이하 설정을 붙여넣으세요.');return}
  setRunning(true);try{const p=await invoke<ImportPreview>('openssh_import_preview',{text:raw});if(!alive.current){discard(p.token);return}token.current=p.token;setPreview(p)}catch(e){if(alive.current)setError(errorText(e))}finally{if(alive.current)setRunning(false)}
 }
 function mark(id:string,value:boolean){if(running||busy||!preview)return;setConfirmed(false);setSelected(old=>value?(old.includes(id)||old.length>=preview.remainingSlots?old:[...old,id]):old.filter(x=>x!==id))}
 const req=preview?selectedImport(preview,revision,selected,confirmed):null;
 async function commit(){if(!req||busy||running)return;setRunning(true);onCommitBusy(true);setError('');try{const r=await invoke<{revision:number;insertedIds:string[]}>('openssh_import_commit',{req});token.current=null;await onImported();if(alive.current){setResult(r.insertedIds.length);setPreview(null);setSelected([]);setConfirmed(false)}}catch(e){discard(req.token);token.current=null;try{await onImported()}catch{}if(alive.current){setError(errorText(e));setConfirmed(false);setPreview(null)}}finally{onCommitBusy(false);if(alive.current)setRunning(false)}}
 const stale=!!preview&&preview.expectedRevision!==revision;
 const locked=busy||running||stale;
 if(result!==null)return <div className="openssh-import"><p role="status">{result}개 세션 가져옴</p><div className="actions"><button className="primary openssh-import-done" onClick={onCancel}>닫기</button></div></div>;
 return <div className="openssh-import">
  {!preview?<form onSubmit={review}><label>OpenSSH 설정 붙여넣기<textarea ref={input} className="openssh-import-text" rows={7} maxLength={32768} spellCheck={false} autoComplete="off" required placeholder={'Host lab\n  HostName 127.0.0.1\n  User admin\n  Port 22'}/></label><p className="muted">세션 이름, 호스트, 사용자, 포트만 가져옵니다.</p><div className="actions"><button type="button" className="light-btn" disabled={running} onClick={onCancel}>취소</button><button className="primary openssh-import-preview" disabled={running||busy}>미리보기</button></div></form>:<>
   <div className="openssh-import-summary"><span>가져올 세션 {selected.length}/{preview.remainingSlots}</span><label className="check"><input type="checkbox" className="openssh-import-all" disabled={locked||preview.rows.length===0||preview.rows.length>preview.remainingSlots} checked={preview.rows.length>0&&selected.length===preview.rows.length} onChange={e=>{setConfirmed(false);setSelected(e.target.checked?preview.rows.map(r=>r.rowId):[])}}/>전체 선택</label></div>
   <div className="openssh-import-rows">{preview.rows.map(r=><label className="check openssh-import-row" key={r.rowId}><input type="checkbox" className="openssh-import-select" data-import-row={r.rowId} checked={selected.includes(r.rowId)} disabled={locked||!selected.includes(r.rowId)&&selected.length>=preview.remainingSlots} onChange={e=>mark(r.rowId,e.target.checked)}/><span><b>{r.name}</b><small>{r.username}@{r.host}:{r.port}</small></span></label>)}</div>
   {!!preview.issues.length&&<div className="openssh-import-issues">{preview.issues.map((r,i)=><div key={i} role={r.fatal?'alert':undefined}> {r.line}행 · {reasonLabel[r.reason]??'지원하지 않는 설정'} </div>)}</div>}
   {stale&&<p className="manager-error">세션 목록이 변경됐습니다. 다시 확인하세요.</p>}
   <label className="check"><input type="checkbox" className="openssh-import-confirm" checked={confirmed} disabled={locked||!selected.length} onChange={e=>setConfirmed(e.target.checked)}/>선택한 정보만 저장 (자동 연결·인증 가져오기 없음)</label>
   <div className="actions"><button type="button" className="light-btn openssh-import-reset" disabled={running} onClick={reset}>다시 붙여넣기</button><button type="button" className="primary openssh-import-commit" disabled={!req||locked} onClick={()=>void commit()}>가져오기 ({selected.length})</button></div>
  </>}
  {error&&<p className="manager-error" role="alert">{error}</p>}
 </div>
}
