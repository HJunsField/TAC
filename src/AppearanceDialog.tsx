
import React,{useEffect,useRef,useState} from 'react';
import {fields,palettes,validHex,checks,paletteStyle,paletteOf,type Theme,type Snapshot,type Prefs,type Mode,type Base,type Palette,type ColorKey} from './appearance';
import {errorText} from './types';
import './appearance.css';
import {useUtilityWindow,UtilityWindowControls} from './UtilityWindowChrome';
type Props={snapshot:Snapshot;systemLight:boolean;hidden:boolean;onApply:(p:Prefs,revision:number)=>Promise<Snapshot>;onClose:()=>void;onKnownHosts:()=>void;connectionSettings?:React.ReactNode};
const fresh=(base:Base='dark'):Theme=>({id:'',name:'',base,colors:{...palettes[base]}});
export default function AppearanceDialog({snapshot,systemLight,hidden,onApply,onClose,onKnownHosts,connectionSettings}:Props){
 const [revision,setRevision]=useState(snapshot.revision),[themes,setThemes]=useState(snapshot.prefs.themes),[mode,setMode]=useState<Mode>(snapshot.prefs.mode);
 const [draft,setDraft]=useState<Theme>(()=>{const t=snapshot.prefs.themes.find(x=>x.id===snapshot.prefs.activeId);return t?{...t,colors:{...t.colors}}:fresh(paletteOf(snapshot.prefs,systemLight).base)});
 const [busy,setBusy]=useState(false),[err,setErr]=useState(''),[section,setSection]=useState<'appearance'|'connection'>('appearance');
 const panel=useRef<HTMLDivElement>(null);const chrome=useUtilityWindow(panel,busy);useEffect(()=>{if(!hidden)panel.current?.querySelector<HTMLButtonElement>('.appearance-close')?.focus()},[hidden]);
 const colors:Palette=mode==='custom'?draft.colors:paletteOf({mode,activeId:null,themes},systemLight).colors;
 const invalidHex=fields.find(([k])=>!validHex(colors[k])),hexOkay=!invalidHex,contrast=hexOkay?checks(colors):[],min=contrast.length?Math.min(...contrast.map(x=>x.value)):0;
 const worst=contrast.reduce<(typeof contrast)[number]|undefined>((a,b)=>!a||b.value<a.value?b:a,undefined);
 const name=draft.name.trim(),duplicate=themes.some(t=>t.id!==draft.id&&t.name.toLowerCase()===name.toLowerCase());
 const custom=mode==='custom',nameOkay=name.length>0&&Array.from(name).length<=45&&new TextEncoder().encode(name).length<=180&&!/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(name),nameInvalid=custom&&(!nameOkay||duplicate);
 const valid=hexOkay&&min>=4.5&&(!custom||(nameOkay&&!duplicate&&(draft.id!==''||themes.length<40)));
 const label=(key:ColorKey)=>fields.find(([k])=>k===key)?.[1]??key;
 const pair=worst?(worst.keys.length===2?worst.keys.map(label).join(' / '):worst.name):'';
 const reason=valid?'':custom&&!name?'테마 이름을 입력하세요.':custom&&!nameOkay?'테마 이름을 확인하세요.':custom&&duplicate?'같은 이름의 테마가 있습니다.':custom&&draft.id===''&&themes.length>=40?'사용자 지정 테마는 최대 40개입니다.':invalidHex?`${invalidHex[1]}: #RRGGBB 형식이 필요합니다.`:worst&&worst.value<4.5?`${pair} 대비 ${(Math.floor(worst.value*100)/100).toFixed(2)}:1 (최소 4.5:1)`:'테마 값을 확인하세요.';
 const colorInvalid=(k:ColorKey)=>!validHex(draft.colors[k])||Boolean(worst&&worst.value<4.5&&worst.keys.includes(k));
 function color(k:ColorKey,value:string){setDraft(old=>({...old,colors:{...old.colors,[k]:value}}));setErr('')}
 async function apply(){
  if(!valid||busy)return;setBusy(true);setErr('');
  try{let next=themes,activeId:string|null=null;if(mode==='custom'){const t={...draft,id:draft.id||crypto.randomUUID(),name,colors:Object.fromEntries(fields.map(([k])=>[k,draft.colors[k].toLowerCase()])) as Palette};next=themes.some(x=>x.id===t.id)?themes.map(x=>x.id===t.id?t:x):[...themes,t];activeId=t.id}
   const a=await onApply({mode,activeId,themes:next},revision);setRevision(a.revision);setThemes(a.prefs.themes);onClose()
  }catch(e){setErr(errorText(e))}finally{setBusy(false)}
 }
 function choose(id:string){const t=themes.find(x=>x.id===id);setDraft(t?{...t,colors:{...t.colors}}:fresh(draft.base));setErr('')}
 function base(b:Base){setDraft(old=>({...old,base:b,colors:{...palettes[b]}}));setErr('')}
 const safeColors=hexOkay?colors:palettes[draft.base];
 const renderColors=(list:typeof fields[number][])=>list.map(([k,label])=><div className="theme-color-row" key={k}><label htmlFor={'hex-'+k}>{label}</label><div className="theme-color-input"><input type="color" aria-label={label+' 색상'} value={validHex(draft.colors[k])?draft.colors[k]:palettes[draft.base][k]} onChange={e=>color(k,e.target.value)}/><input id={'hex-'+k} data-theme-hex={k} maxLength={7} value={draft.colors[k]} aria-invalid={colorInvalid(k)} aria-describedby={colorInvalid(k)?"theme-save-reason":undefined} onChange={e=>color(k,e.target.value)} spellCheck={false} autoComplete="off"/></div></div>);
 return <div className="appearance-overlay utility-window-overlay" data-utility-kind="appearance" data-utility-mode={chrome.mode} hidden={hidden} onKeyDown={e=>{if(e.key==='Escape'&&!busy){e.stopPropagation();onClose()}}}><div className="appearance-panel" data-tac-task-window={chrome.mode} role="dialog" aria-modal={chrome.mode!=="minimized"} aria-label="환경 설정" ref={panel}>
 <header data-tac-task-title onDoubleClick={chrome.titleDoubleClick}><b>환경 설정</b><UtilityWindowControls chrome={chrome}/><button className="icon appearance-close" aria-label="환경 설정 닫기" disabled={busy} onClick={onClose}>×</button></header><div className="appearance-layout"><nav aria-label="설정 범위"><button className={"appearance-nav "+(section==='appearance'?'active':'')} aria-current={section==='appearance'?'page':undefined} onClick={()=>setSection('appearance')}>일반·화면</button>{connectionSettings&&<button className={"appearance-nav "+(section==='connection'?'active':'')} aria-current={section==='connection'?'page':undefined} onClick={()=>setSection('connection')}>연결 설정</button>}<button className="appearance-nav settings-known-hosts" disabled={busy} onClick={onKnownHosts}>호스트 키 관리</button></nav>
 <section className="appearance-content">{section==='connection'?connectionSettings:<><h2>일반·화면</h2><label className="theme-label">테마<select className="appearance-mode" value={mode} onChange={e=>{setMode(e.target.value as Mode);setErr('')}}><option value="system">시스템 기본</option><option value="dark">다크</option><option value="light">라이트</option><option value="custom">사용자 지정</option></select></label>
 {mode==='custom'&&<div className="theme-meta"><label>저장된 테마<select className="appearance-saved" value={draft.id} onChange={e=>choose(e.target.value)}><option value="">새 사용자 지정 테마</option>{themes.map(t=><option key={t.id} value={t.id}>{t.name}</option>)}</select></label><label>테마 이름<input className="appearance-name" value={draft.name} maxLength={45} required aria-invalid={nameInvalid} aria-describedby={nameInvalid?"theme-save-reason":undefined} placeholder="Workbench Olive" onChange={e=>{setDraft(old=>({...old,name:e.target.value}));setErr('')}}/></label><label>기본 배색<select className="appearance-base" value={draft.base} onChange={e=>base(e.target.value as Base)}><option value="dark">어두운 기반</option><option value="light">밝은 기반</option></select></label></div>}
 <div className="appearance-preview" style={paletteStyle(safeColors)}><div className="appearance-preview-head">TAC / WORKBENCH</div><div className="appearance-preview-body"><aside><b>저장된 세션</b><div className="appearance-preview-selected">ubuntu-lab <small>SSH · 연결됨</small></div></aside><main><b>ubuntu-lab</b><div className="appearance-preview-term"><span>admin@ubuntu:~$</span> show status<br/>Connection active<br/><small>UTF-8 · xterm-256color</small><br/><em>System ready</em></div></main></div></div>
 {mode==='custom'&&<><h3>인터페이스</h3><div className="theme-color-grid">{renderColors(fields.slice(0,10))}</div><h3>터미널</h3><div className="theme-color-grid">{renderColors(fields.slice(10))}</div></>}
  </>}</section></div>{section==='appearance'&&<footer className={reason||err?'theme-save-blocked':undefined}>{(reason||err)&&<p id="theme-save-reason" className="theme-save-reason" role={reason?'status':'alert'} aria-live="polite">{reason||err}</p>}<button className="light-btn appearance-reset" disabled={mode!=='custom'||busy} onClick={()=>base(draft.base)}>기본값으로</button><span className="grow"/><button className="light-btn appearance-cancel" disabled={busy} onClick={onClose}>취소</button><button className="primary appearance-apply" disabled={!valid||busy} aria-describedby={reason||err?"theme-save-reason":undefined} onClick={()=>void apply()}>{mode==='custom'?'저장 및 적용':'적용'}</button></footer>}
 </div></div>
}
