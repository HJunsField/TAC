import {useEffect,useRef,useState,type RefObject} from 'react';
import type {Terminal} from '@xterm/xterm';
import {MAX_QUERY,type SearchOptions,type SearchResult} from './terminalSearchEngine';
import {snapshotTerminal,offsetAnchor,hitCells} from './terminalSearchBuffer';
import './terminalSearch.css';

type Selection={start:number;end:number;query:string;regex:boolean;matchCase:boolean;cols:number;type:string;text:string};
const workerTimeout=900;
export default function TerminalSearch({terminal,active,visible,open,onClose}:{terminal:RefObject<Terminal|null>;active:boolean;visible:boolean;open:boolean;onClose:()=>void}){
    const [query,setQuery]=useState(''),[regex,setRegex]=useState(false),[matchCase,setMatchCase]=useState(false),[status,setStatus]=useState(''),[busy,setBusy]=useState(false);
    const input=useRef<HTMLInputElement>(null),worker=useRef<Worker|null>(null),timer=useRef<number>(0),request=useRef(0),chosen=useRef<Selection|null>(null);
    function cancel(){request.current++;worker.current?.terminate();worker.current=null;window.clearTimeout(timer.current)}
    function clearOwnedSelection(){
        const term=terminal.current,s=chosen.current,p=term?.getSelectionPosition();
        // Do not destroy a user's independent text selection.
        if(term&&s&&p&&p.start.y*term.cols+p.start.x===s.start&&term.getSelection()===s.text)term.clearSelection();
        chosen.current=null;
    }
    function clearQuery(){cancel();setBusy(false);setStatus('');clearOwnedSelection();setQuery('');input.current?.focus()}
    function close(){
        cancel();setBusy(false);setStatus('');clearOwnedSelection();onClose();
        if(active&&visible)requestAnimationFrame(()=>terminal.current?.focus());
    }
    useEffect(()=>{if(open&&active&&visible)input.current?.focus()},[open,active,visible]);
    useEffect(()=>{if(!open||!active||!visible){cancel();setBusy(false)}return cancel},[open,active,visible]);
    function run(direction:SearchOptions['direction'],strict:boolean){
        cancel();
        const term=terminal.current;if(!term||!open||!active||!visible)return;
        if(!query){setStatus('');setBusy(false);return}
        const snapshot=snapshotTerminal(term);
        const prior=chosen.current,selection=term.getSelectionPosition();
        const same=prior&&prior.query===query&&prior.regex===regex&&prior.matchCase===matchCase&&prior.cols===snapshot.cols&&prior.type===snapshot.type&&selection&&term.getSelection()===prior.text;
        const anchorCell=same?selection.start.y*snapshot.cols+selection.start.x:term.buffer.active.viewportY*snapshot.cols;
        const options:SearchOptions={query,regex,matchCase,direction,anchor:offsetAnchor(snapshot,anchorCell),strict:Boolean(strict&&same)};
        setBusy(true);setStatus('검색 중…');const token=request.current;
        let task:Worker;
        try{task=new Worker(new URL('./terminalSearch.worker.ts',import.meta.url),{type:'module'})}
        catch{setStatus('검색 작업을 시작할 수 없습니다.');setBusy(false);return}
        worker.current=task;
        function finish(message:string){if(token!==request.current)return;cancel();setBusy(false);setStatus(message)}
        timer.current=window.setTimeout(()=>finish('검색 시간이 초과되었습니다. 검색어 또는 정규식을 줄여 주세요.'),workerTimeout);
        task.onerror=()=>finish('검색 중 오류가 발생했습니다.');
        task.onmessage=(event:MessageEvent<SearchResult>)=>{
            if(token!==request.current)return;
            const result=event.data;if(result.error){finish(result.error);return}
            if(!result.hit){finish(snapshot.limited?'검색 범위 내 결과 없음 (최근 버퍼만)':'검색 결과 없음');return}
            const match=hitCells(snapshot,result.hit);
            if(!match){finish('검색 항목 위치를 확인할 수 없습니다.');return}
            // Output, scrolling or a resize may invalidate coordinates while
            // the worker runs. Re-snapshot only on a successful result and
            // require the exact selected text still maps to the same cells.
            const fresh=snapshotTerminal(term);
            if(fresh.cols!==snapshot.cols||fresh.type!==snapshot.type){finish('터미널 크기 또는 버퍼 변경 — 다시 검색하세요.');return}
            const row=fresh.lines.find(line=>line.starts.includes(match.start));
            const start=row?.starts.indexOf(match.start)??-1;
            if(!row||start<0||row.text.slice(start,start+match.text.length)!==match.text||row.ends[start+match.text.length-1]!==match.end){finish('터미널 출력 변경 — 다시 검색하세요.');return}
            term.select(match.start%snapshot.cols,Math.floor(match.start/snapshot.cols),match.end-match.start);
            term.scrollToLine(Math.floor(match.start/snapshot.cols));
            chosen.current={...match,query,regex,matchCase,cols:snapshot.cols,type:snapshot.type};
            finish(result.hit.index+' / '+result.total+(snapshot.limited?' · 최근 버퍼':''));
        };
        task.postMessage({lines:snapshot.lines.map(line=>line.text),options});
    }
    // Input search is local, debounced, and only runs while the active view is open.
    useEffect(()=>{
        if(!open||!active||!visible)return;
        const delay=window.setTimeout(()=>run('next',false),160);
        return ()=>{window.clearTimeout(delay);cancel()};
        // Terminal refs and search settings are the intentional dependencies.
    },[query,regex,matchCase,open,active,visible]);
    if(!open||!active||!visible)return null;
    return <form role="search" aria-label="터미널 찾기" className="terminal-search-dock" onSubmit={event=>{event.preventDefault();run('next',true)}} onKeyDown={event=>{if((event.ctrlKey||event.metaKey)&&!event.altKey&&!event.shiftKey&&event.key.toLowerCase()==='f'){event.preventDefault();event.stopPropagation();input.current?.focus()}else if(event.key==='Escape'){event.preventDefault();event.stopPropagation();close()}else if(event.key==='Enter'&&event.shiftKey){event.preventDefault();run('previous',true)}else if(event.key==='Enter'&&event.target===input.current){event.preventDefault();if(!busy)run('next',true)}}}>
        <div className="terminal-search-row"><div className="terminal-search-field"><input ref={input} id="terminal-find-input" aria-label="터미널 출력 검색" placeholder="검색어" maxLength={MAX_QUERY} value={query} onChange={event=>setQuery(event.target.value)} autoComplete="off" spellCheck={false}/>{query&&<button type="button" className="terminal-search-clear" aria-label="검색어 지우기" title="검색어 지우기" onClick={clearQuery}>×</button>}</div><div className="terminal-search-controls">
        <button type="button" className="terminal-search-option" aria-label="대소문자 구분" title="대소문자 구분" aria-pressed={matchCase} onClick={()=>setMatchCase(!matchCase)}>Aa</button>
        <button type="button" className="terminal-search-option" aria-label="정규식 검색" title="정규식 검색 (예: error.*timeout)" aria-pressed={regex} onClick={()=>setRegex(!regex)}>.*</button>
        <button type="button" aria-label="이전 검색 결과" title="이전 (Shift+Enter)" disabled={!query||busy} onClick={()=>run('previous',true)}>↑</button>
        <button type="submit" aria-label="다음 검색 결과" title="다음 (Enter)" disabled={!query||busy}>↓</button>
        </div><span className="terminal-search-status" role="status" aria-live="polite">{status}</span>
        <button type="button" className="terminal-search-close" aria-label="찾기 닫기" title="닫기 (Esc)" onClick={close}>×</button></div>
    </form>
}
