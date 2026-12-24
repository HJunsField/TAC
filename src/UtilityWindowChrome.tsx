import {useRef,useState,type RefObject,type MouseEvent,type ReactNode,type FormEvent} from 'react';
import {applyFloatingBox,boxOf} from './floatingResize';
import {clampUtilityBox,maximizedUtilityBox,type UtilityBox} from './utilityWindowGeometry';

export type UtilityMode='normal'|'maximized'|'minimized';
export function useUtilityWindow(panel:RefObject<HTMLElement|null>,busy:boolean,onMinimize?:()=>void,canMinimize=true){
 const [mode,setMode]=useState<UtilityMode>('normal');const restoreBox=useRef<UtilityBox|null>(null),minBox=useRef<UtilityBox|null>(null),resume=useRef<'normal'|'maximized'>('normal');
 const priorFocus=useRef<HTMLElement|null>(document.activeElement instanceof HTMLElement?document.activeElement:null);
 function geometry(b:UtilityBox){const p=panel.current;if(p)applyFloatingBox(p,clampUtilityBox(b,window.innerWidth,window.innerHeight))}
 function focusHeader(){requestAnimationFrame(()=>panel.current?.querySelector<HTMLButtonElement>('[data-utility-control]:not([disabled])')?.focus())}
 function toggleMax(){const p=panel.current;if(!p||busy||mode==='minimized')return;
  if(mode==='normal'){restoreBox.current=boxOf(p.getBoundingClientRect());geometry(maximizedUtilityBox(window.innerWidth,window.innerHeight));setMode('maximized')}
  else if(restoreBox.current){geometry(restoreBox.current);setMode('normal')}
 }
 function toggleMin(){const p=panel.current;if(!p||busy)return;
  if(mode!=='minimized'&&(!canMinimize||p.querySelector('input.profile-vault-confirm:checked,input.serial-profile-remove:checked,input.sftp-profile-reset:checked')))return;if(mode==='minimized'){const next=resume.current;const b=next==='maximized'?maximizedUtilityBox(window.innerWidth,window.innerHeight):minBox.current;if(b)geometry(b);setMode(next);focusHeader();return}
  const secret=p.querySelector<HTMLInputElement>('.new-profile-password');if(secret)secret.value='';minBox.current=boxOf(p.getBoundingClientRect());resume.current=mode;onMinimize?.();setMode('minimized');requestAnimationFrame(()=>{const prev=priorFocus.current;if(prev?.isConnected&&prev.getClientRects().length>0)prev.focus();else p.querySelector<HTMLButtonElement>('[data-utility-control]')?.focus()})
 }
 function titleDoubleClick(e:MouseEvent<HTMLElement>){if(e.target instanceof Element&&e.target.closest('button,input,select,textarea,a,[role=button]'))return;e.preventDefault();if(mode==='minimized')toggleMin();else toggleMax()}
 return {mode,toggleMax,toggleMin,titleDoubleClick,busy,canMinimize};
}
type Chrome=ReturnType<typeof useUtilityWindow>;
export function UtilityWindowControls({chrome}:{chrome:Chrome}){
 const minimized=chrome.mode==='minimized',maximized=chrome.mode==='maximized';const restore='\uBCF5\uC6D0',min='\uCD5C\uC18C\uD654',max='\uCD5C\uB300\uD654';
 return <span className="utility-window-controls">
  <button type="button" className="icon utility-minimize" data-utility-control aria-label={minimized?restore:min} title={minimized?restore:min} disabled={chrome.busy||(!chrome.canMinimize&&!minimized)} onClick={chrome.toggleMin}><svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth={1.7}>{minimized?<path d="M5 10h14v9H5z M8 10V5h11v5"/>:<path d="M5 17h14"/>}</svg></button>
  {!minimized&&<button type="button" className="icon utility-maximize" data-utility-control aria-label={maximized?restore:max} title={maximized?restore:max} disabled={chrome.busy} onClick={chrome.toggleMax}><svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth={1.7}>{maximized?<path d="M5 10h11v9H5z M9 10V5h10v10h-3"/>:<path d="M5 5h14v14H5z"/>}</svg></button>}
 </span>
}
export function UtilityModal({kind,title,children,onClose,busy=false,critical=false,overlayClass='',panelClass='',closeClass='',onSubmit,closeOnBackdrop=false,ariaLabel}:{kind:string;title:ReactNode;children:ReactNode;onClose:()=>void;busy?:boolean;critical?:boolean;overlayClass?:string;panelClass?:string;closeClass?:string;onSubmit?:(e:FormEvent<HTMLFormElement>)=>void;closeOnBackdrop?:boolean;ariaLabel?:string}){
 const panel=useRef<HTMLElement>(null),chrome=useUtilityWindow(panel,busy,undefined,!critical),mode=chrome.mode;
 const body=<><header className="modal-head" data-tac-task-title onDoubleClick={critical?undefined:chrome.titleDoubleClick}><h2>{title}</h2>{!critical&&<UtilityWindowControls chrome={chrome}/>}<button type="button" className={'icon '+closeClass} aria-label="닫기" title="닫기" disabled={busy} onClick={onClose}>×</button></header>{children}</>;
 const attrs={className:'connect '+panelClass,'data-tac-task-window':mode,role:'dialog','aria-modal':mode!=='minimized','aria-label':ariaLabel??String(title)};
 return <div className={'modal utility-window-overlay '+overlayClass} data-utility-kind={kind} data-utility-mode={mode} onKeyDown={e=>{if(e.key==='Escape'&&!busy){e.stopPropagation();onClose()}}} onClick={e=>{if(closeOnBackdrop&&e.target===e.currentTarget&&!busy)onClose()}}>{onSubmit?<form {...attrs} ref={el=>{panel.current=el}} onSubmit={onSubmit}>{body}</form>:<div {...attrs} ref={el=>{panel.current=el}}>{body}</div>}</div>
}