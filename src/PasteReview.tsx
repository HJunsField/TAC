
import {useEffect,useRef,useState} from 'react';
import {inspectPaste,PASTE_LIMIT,removeUnsafe} from './terminalClipboard';
import './pasteReview.css';
import {validComposeText,type ComposeDraft} from './snippetCompose';
export type Review={id:number;text:string;title:string;compose?:ComposeDraft};
export default function PasteReview({review,onCancel,onConfirm}:{review:Review;onCancel:()=>void;onConfirm:(id:number,value:string)=>boolean|Promise<boolean>}){
 const [text,setText]=useState(review.text),[error,setError]=useState(false),[oversized,setOversized]=useState(false),[pending,setPending]=useState(false),input=useRef<HTMLTextAreaElement>(null),panel=useRef<HTMLDivElement>(null);
 const meta=inspectPaste(text);
 useEffect(()=>{input.current?.focus()},[]);
 return <div className="paste-review-overlay"><div ref={panel} role="dialog" aria-modal="true" aria-label="붙여넣기 검토" className="paste-review-panel" onKeyDown={e=>{
  if(e.key==='Escape'){e.stopPropagation();e.preventDefault();onCancel()}
  if(e.key==='Tab'){const all=Array.from(panel.current?.querySelectorAll<HTMLElement>('button:not(:disabled),textarea')??[]);const i=all.indexOf(document.activeElement as HTMLElement);if((e.shiftKey&&i===0)||(!e.shiftKey&&i===all.length-1)){e.preventDefault();all[e.shiftKey?all.length-1:0]?.focus()}}
 }}>
 <header><h2>{review.compose?'스니펫 입력':'붙여넣기'}</h2><button className="icon paste-review-close" aria-label="붙여넣기 닫기" onClick={onCancel}>×</button></header>
 <div className="paste-review-info"><b className="paste-target">{review.title}</b><span>{meta.lines||'–'}줄 · {meta.bounded?meta.bytes:'한도 초과'} B</span></div>
 <textarea aria-label="전송할 텍스트" className="paste-review-text" ref={input} spellCheck={false} autoComplete="off" value={text} onChange={e=>{const v=e.target.value;if(v.length<=PASTE_LIMIT){setText(v);setError(false);setOversized(false)}else setOversized(true)}}/>
 {review.compose&&!validComposeText(text)&&<p className="paste-review-note">한 줄의 일반 텍스트만 입력할 수 있습니다. Enter는 추가하지 않습니다.</p>}{!review.compose&&meta.lines>1&&<p className="paste-review-note">여러 줄 입력은 원격에서 명령을 실행할 수 있습니다.</p>}
 {meta.unsafe>0&&<p className="paste-review-note" role="alert">지원하지 않는 제어문자 {meta.unsafe}개를 제거해야 전송할 수 있습니다. <button className="light-btn paste-remove-controls" onClick={()=>{setText(removeUnsafe(text));setError(false);setOversized(false)}}>제거</button></p>}
 {(!meta.bounded||oversized)&&<p className="paste-review-note" role="alert">128KiB 입력 한도를 초과했습니다.</p>}
 {error&&<p className="paste-review-note" role="alert">연결 또는 대기열 상태가 변경되었습니다. 다시 확인하세요.</p>}
 <footer><button className="light-btn paste-review-cancel" onClick={onCancel}>취소</button><button className="primary paste-review-confirm" disabled={!meta.valid||oversized||pending||!!review.compose&&!validComposeText(text)} onClick={async()=>{if(pending)return;setPending(true);try{if(!await onConfirm(review.id,text))setError(true)}catch{setError(true)}finally{setPending(false)}}}>{review.compose?'텍스트 입력':'전송'}</button></footer>
 </div></div>
}
