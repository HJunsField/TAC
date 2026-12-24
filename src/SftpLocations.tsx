import React,{useEffect,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText} from './types';
export type LocationDestination={kind:'initial'|'last'}|{kind:'bookmark';id:string};
type Edit={kind:'bookmarkCurrent'|'initialCurrent'|'clearInitial'|'clearLast'}|{kind:'removeBookmark';id:string}|{kind:'rememberLast';enabled:boolean};
type Locations={revision:string;initial:string|null;last:string|null;rememberLast:boolean;bookmarks:{id:string;path:string}[]};
type Catalog={locations:Locations;canSaveCurrent:boolean};
export default function SftpLocations({sessionId,pageEpoch,expectedLease,disabled,onNavigate,onError}:{sessionId:string;pageEpoch:string;expectedLease?:string;disabled:boolean;onNavigate:(target:LocationDestination,revision:string)=>Promise<void>;onError:(e:string)=>void}){
 const [data,setData]=useState<Catalog|null>(null),[open,setOpen]=useState(false),[working,setWorking]=useState(false);
 const [reload,setReload]=useState(0);
 useEffect(()=>{let live=true;setData(null);invoke<Catalog>('sftp_location_catalog',{sessionId,pageEpoch,expectedLease}).then(v=>{if(live)setData(v)}).catch(e=>{if(live)onError(errorText(e))});return()=>{live=false}},[sessionId,pageEpoch,expectedLease,reload]);
 async function apply(edit:Edit){if(!data||working||disabled)return;setWorking(true);try{const v=await invoke<Catalog>('sftp_location_apply',{sessionId,pageEpoch,expectedLease,expectedRevision:data.locations.revision,edit,confirmed:true});setData(v)}catch(e){onError(errorText(e));setReload(n=>n+1)}finally{setWorking(false)}}
 async function go(target:LocationDestination){if(!data||working||disabled)return;setWorking(true);try{await onNavigate(target,data.locations.revision)}finally{setWorking(false)}}
 const v=data?.locations,locked=working||disabled||!v;
 return <div className="sftp-locations" data-ready={data?'yes':'no'}>
  <button className="light-btn sftp-location-toggle" aria-expanded={open} aria-label="저장한 위치" title="저장한 위치" disabled={disabled} onClick={()=>setOpen(x=>!x)}>☆ 위치</button>
  {open&&<div className="sftp-location-panel">
   <div className="sftp-location-actions">
    <button className="light-btn sftp-location-bookmark" disabled={locked||!data?.canSaveCurrent} onClick={()=>void apply({kind:'bookmarkCurrent'})}>현재 위치 추가</button>
    <button className="light-btn sftp-location-set-initial" disabled={locked||!data?.canSaveCurrent} onClick={()=>void apply({kind:'initialCurrent'})}>초기 위치 지정</button>
    <label><input type="checkbox" className="sftp-location-remember" checked={v?.rememberLast??false} disabled={locked||!data?.canSaveCurrent} onChange={e=>void apply({kind:'rememberLast',enabled:e.target.checked})}/> 마지막 위치 기억</label>
   </div>
   {v?.initial&&<div className="sftp-location-row"><button className="light-btn sftp-location-initial" title={v.initial} disabled={locked} onClick={()=>void go({kind:'initial'})}>초기 · {v.initial}</button><button className="icon" title="초기 위치 해제" aria-label="초기 위치 해제" disabled={locked} onClick={()=>void apply({kind:'clearInitial'})}>×</button></div>}
   {v?.last&&<div className="sftp-location-row"><button className="light-btn sftp-location-last" title={v.last} disabled={locked} onClick={()=>void go({kind:'last'})}>마지막 · {v.last}</button><button className="icon" title="마지막 위치 지우기" aria-label="마지막 위치 지우기" disabled={locked} onClick={()=>void apply({kind:'clearLast'})}>×</button></div>}
   {v?.bookmarks.map(b=><div className="sftp-location-row" key={b.id}><button className="light-btn sftp-location-go" data-bookmark-id={b.id} data-bookmark-path={b.path} title={b.path} disabled={locked} onClick={()=>void go({kind:'bookmark',id:b.id})}>{b.path}</button><button className="icon" title="저장 위치 삭제" aria-label={b.path+' 저장 위치 삭제'} disabled={locked} onClick={()=>void apply({kind:'removeBookmark',id:b.id})}>×</button></div>)}
  </div>}
 </div>
}
