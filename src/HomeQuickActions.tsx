import {useEffect,useState} from 'react';
import type {ReactNode} from 'react';
import type {Catalog} from './profileCatalog';
import {DRAG_MIME} from './ProfileFolderTree';
import {SFTP_PROFILE_DRAG_MIME} from './autoPlacementPolicy';
import {metaOf,filteredProfiles} from './profileCatalog';
import type {Profile,Tab} from './types';
import brand128 from './brand/orbital-128.png';
import './homeWorkspace.css';
type Props={catalog:Catalog;sftpSources:Tab[];fixtureMode:boolean;icon:(name:string)=>ReactNode;
 onSsh:()=>void;onSerial:()=>void;onSftpSaved:(p:Profile)=>void;onSftpLinked:(t:Tab)=>void;onSftpConfigure:(p:Profile)=>void;
 onProfile:(p:Profile)=>void};
const name=(p:Profile)=>p.name||p.host;
export default function HomeQuickActions({catalog,sftpSources,fixtureMode,icon,onSsh,onSerial,onSftpSaved,onSftpLinked,onSftpConfigure,onProfile}:Props){
 const [chooser,setChooser]=useState(false);
 const favorite=filteredProfiles(catalog,'',null,true,true).slice(0,4);
 const recent=[...(catalog.recent??[])].filter(r=>Number.isSafeInteger(r.order)&&r.order>0).sort((a,b)=>b.order-a.order)
  .map(r=>catalog.profiles.find(p=>p.id===r.profileId)).filter((p):p is Profile=>!!p).slice(0,4);
 const saved=catalog.profiles.filter(p=>p.id&&p.sftp),unconfigured=catalog.profiles.filter(p=>p.id&&!p.sftp);
 const shortcuts=(heading:string,kind:'favorite'|'recent',rows:Profile[])=><section className="home-shortcut-panel" data-kind={kind} aria-label={heading}>
  <h3>{icon(kind==='favorite'?'star':'clock')}{heading}</h3>
  {rows.length?<div className="home-shortcut-list">{rows.map(p=><button key={p.id} className="home-shortcut-item" data-profile-id={p.id} draggable={!!p.id} onDragStart={e=>{if(!p.id){e.preventDefault();return}e.dataTransfer.effectAllowed="copy";e.dataTransfer.setData(DRAG_MIME,JSON.stringify([p.id]))}} onClick={()=>onProfile(p)} title={name(p)+' · '+p.host+':'+p.port}>
    <span className="home-shortcut-name">{name(p)}</span><span className="home-shortcut-host">{p.host}:{p.port}</span><span className="badge">SSH</span>
  </button>)}</div>:<p className="home-shortcut-empty">{kind==='favorite'?'즐겨찾기한 세션이 없습니다.':'최근 연결이 없습니다.'}</p>}
 </section>;
 return <div className="home-quick-area">
  <div className="home-welcome">
   <div className="big-mark"><img className="brand-orbital" src={brand128} alt="" width={84} height={84} draggable={false}/></div>
   <h2>새 작업 공간</h2>
   <button className="primary home-quick-connect" onClick={onSsh}>빠른 연결</button>
  </div>
  <div className="home-connection-grid" aria-label="연결 방식">
   <button className="home-connection-card home-ssh-launch" aria-label="SSH 연결" onClick={onSsh}>{icon('terminal')}<strong>SSH</strong></button>
   <button className="home-connection-card home-sftp-launch" aria-label="SFTP 연결 대상 선택" aria-expanded={chooser} onClick={()=>setChooser(v=>!v)}>{icon('folder')}<strong>SFTP</strong></button>
   <button className="home-connection-card home-serial-launch" aria-label="시리얼 콘솔" disabled={!fixtureMode} title={fixtureMode?'합성 Serial 콘솔':'실제 장치 검증 후 사용'} onClick={onSerial}>{icon('serial')}<strong>Serial</strong>{fixtureMode?<span className="badge">MOCK</span>:<span className="badge">준비 중</span>}</button>
  </div>
  {chooser&&<section className="home-sftp-chooser" aria-label="SFTP 연결 대상">
    <div className="home-chooser-head"><h3>SFTP 연결 대상</h3><button type="button" className="icon home-sftp-close" aria-label="SFTP 연결 대상 닫기" onClick={()=>setChooser(false)}>{icon('close')}</button></div>
    {!saved.length&&!sftpSources.length&&!unconfigured.length?<p className="muted">저장된 SFTP 또는 열린 SSH 세션이 없습니다.</p>:<div className="home-shortcut-list">
      {saved.map(p=><button key={'saved:'+p.id} className="home-shortcut-item home-sftp-saved-choice" data-profile-id={p.id} draggable={!!p.id} onDragStart={e=>{if(!p.id||!p.sftp){e.preventDefault();return}e.dataTransfer.effectAllowed="copy";e.dataTransfer.setData(SFTP_PROFILE_DRAG_MIME,JSON.stringify({profileId:p.id,generation:p.sftp.generation}))}} onClick={()=>{setChooser(false);onSftpSaved(p)}}><span className="home-shortcut-name">{name(p)}</span><span className="home-shortcut-host">{p.sftp!.host}:{p.sftp!.port}</span><span className="badge">SFTP</span></button>)}
      {unconfigured.map(p=><button key={'configure:'+p.id} className="home-shortcut-item home-sftp-configure-choice" data-profile-id={p.id} onClick={()=>{setChooser(false);onSftpConfigure(p)}} title="이 프로필의 SFTP 연결을 먼저 설정합니다"><span className="home-shortcut-name">{name(p)}</span><span className="home-shortcut-host">{p.host}:{p.port}</span><span className="badge">설정</span></button>)}
      {sftpSources.map(t=><button key={'ssh:'+t.id} className="home-shortcut-item home-sftp-ssh-choice" data-session-id={t.id} onClick={()=>{setChooser(false);onSftpLinked(t)}}><span className="home-shortcut-name">{name(t.profile)}</span><span className="home-shortcut-host">{t.profile.host}:{t.profile.port}</span><span className="badge">SSH</span></button>)}
    </div>}
  </section>}
  <div className="home-shortcut-grid">{shortcuts('즐겨찾기','favorite',favorite)}{shortcuts('최근 연결','recent',recent)}</div>
 </div>
}