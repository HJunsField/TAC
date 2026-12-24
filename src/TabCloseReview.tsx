import {useEffect,useRef,useState} from 'react';
import './tabCloseReview.css';
import type {ClosePlan,Mode} from './tabClosePolicy';
const labels={current:'현재 탭',others:'다른 탭',right:'오른쪽 탭',all:'모든 탭'};
export default function TabCloseReview({plan,busy,onCancel,onConfirm,error,initialMode='retained-only'}:{plan:ClosePlan;busy:boolean;onCancel:()=>void;onConfirm:(keys:string[],mode:Mode)=>void;error:string;initialMode?:Mode}){
 const panel=useRef<HTMLElement>(null);useEffect(()=>{panel.current?.querySelector<HTMLInputElement>('input[type=radio]')?.focus()},[]);
 const [mode,setMode]=useState<Mode>(initialMode);
 const [keys,setKeys]=useState<string[]>(()=>plan.rows.filter(r=>!r.blocked).map(r=>r.key));
 const eligible=plan.rows.filter(r=>!r.blocked&&(mode==='end-close'||mode==='end-retain'&&r.liveCount>0||mode==='retained-only'&&r.liveCount===0)),eligibleSet=new Set(eligible.map(r=>r.key));
 const selected=keys.filter(k=>eligibleSet.has(k));
 const live=plan.rows.filter(r=>selected.includes(r.key)).reduce((n,r)=>n+r.liveCount,0);
 const retained=plan.rows.filter(r=>selected.includes(r.key)).reduce((n,r)=>n+r.retainedCount,0);
 return <div className="modal tab-close-review"><section ref={panel} className="connect tab-close-panel" role="alertdialog" aria-modal="true" aria-label="연결 종료 또는 보관 정리" onKeyDown={e=>{if(e.key==='Escape'&&!busy){e.preventDefault();e.stopPropagation();onCancel()}if(e.key==='Tab'){const all=Array.from(panel.current?.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled)')??[]);const i=all.indexOf(document.activeElement as HTMLElement);if(all.length&&((e.shiftKey&&i===0)||(!e.shiftKey&&i===all.length-1))){e.preventDefault();all[e.shiftKey?all.length-1:0]?.focus()}}}}>
 <header className="modal-head"><h2>{labels[plan.scope]} 검토</h2><button className="icon" aria-label="닫기" title="닫기" disabled={busy} onClick={onCancel}>×</button></header>
 <fieldset className="tab-close-modes" disabled={busy}><label className="check"><input type="radio" name="tab-close-mode" value="retained-only" checked={mode==='retained-only'} onChange={()=>setMode('retained-only')}/>종료된 탭만 닫기</label><label className="check"><input type="radio" name="tab-close-mode" value="end-close" checked={mode==='end-close'} onChange={()=>setMode('end-close')}/>연결 종료 후 탭 닫기</label><label className="check"><input type="radio" name="tab-close-mode" value="end-retain" checked={mode==='end-retain'} onChange={()=>setMode('end-retain')}/>연결만 종료 (탭 유지)</label></fieldset>
 <label className="check"><input className="tab-close-all-select" type="checkbox" disabled={busy||!eligible.length} checked={eligible.length>0&&selected.length===eligible.length} onChange={e=>setKeys(e.target.checked?eligible.map(r=>r.key):[])}/>선택 전체 · {selected.length}개 탭</label>
 <div className="tab-close-rows">{plan.rows.map(r=><label key={r.key} className="check tab-close-row" data-close-key={r.key}><input type="checkbox" className="tab-close-item" disabled={busy||!eligibleSet.has(r.key)} checked={selected.includes(r.key)} onChange={e=>setKeys(old=>e.target.checked?[...old.filter(x=>x!==r.key),r.key]:old.filter(x=>x!==r.key))}/><span className="badge">{r.kind.toUpperCase()}</span><span className="grow">{r.title}</span><span className="muted">{r.blocked??(r.state==='mixed'?r.liveCount+' 연결 / '+r.retainedCount+' 보관':r.state==='live'?'연결 중':'보관 / 미연결')}</span></label>)}</div>
 <p className="muted tab-close-summary">{live}개 연결 종료 · {mode==='end-retain'?retained+'개 보관 유지':selected.length+'개 탭 닫기'}</p>
 {error&&<p role="alert" className="manager-error">{error}</p>}
 <div className="actions"><button className="light-btn tab-close-cancel" disabled={busy} onClick={onCancel}>취소</button><button className="primary tab-close-confirm" disabled={busy||!selected.length||!!error} onClick={()=>onConfirm(selected,mode)}>{busy?'처리 중…':mode==='end-retain'?'확인 후 종료':'확인 후 닫기'}</button></div>
 </section></div>
}
