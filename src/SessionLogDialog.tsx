import {useEffect,useRef,useState,useId} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText} from './types';
import type {Hit,SearchOptions,SearchResult} from './terminalSearchEngine';
import {MAX_QUERY} from './terminalSearchEngine';
import {type LogSnapshot,type LogSession,validSnapshot,labelState} from './sessionLogTypes';
import './sessionLog.css';
import {useUtilityWindow,UtilityWindowControls} from './UtilityWindowChrome';

const SEARCH_TIMEOUT=900;
export default function SessionLogDialog({initialId,onClose}:{initialId?:string;onClose:()=>void}){
    const heading=useId(),root=useRef<HTMLDivElement>(null),list=useRef<HTMLSelectElement>(null),resultRow=useRef<HTMLDivElement>(null);
    const [historyAvailable,setHistoryAvailable]=useState(false),[historyMode,setHistoryMode]=useState(false);
    const [sessions,setSessions]=useState<LogSession[]>([]),[selected,setSelected]=useState(initialId||''),[snapshot,setSnapshot]=useState<LogSnapshot|null>(null);
    const [busy,setBusy]=useState(false),[error,setError]=useState(''),[query,setQuery]=useState(''),[matchCase,setMatchCase]=useState(false),[regex,setRegex]=useState(false),[hit,setHit]=useState<Hit|null>(null),[searchStatus,setSearchStatus]=useState('');
    const alive=useRef(true),request=useRef(0),searchGeneration=useRef(0),searchWorker=useRef<Worker|null>(null),searchTimer=useRef<number>(0);
    function cancelSearch(){searchGeneration.current++;searchWorker.current?.terminate();searchWorker.current=null;window.clearTimeout(searchTimer.current)}
    function clearView(){cancelSearch();setSnapshot(null);setHit(null);setQuery('');setSearchStatus('')}
    const chrome=useUtilityWindow(root,busy,()=>{request.current++;clearView();setBusy(false)});
    async function loadSessions(historical=historyMode){
        const n=++request.current;setBusy(true);setError('');clearView();
        try{const rows:LogSession[]=historical?(await invoke<{id:string;segments:number;bytes:number}[]>('historical_log_list')).map(r=>({id:r.id,host:"",port:0,state:"closed",recording:false,historyBytes:r.bytes,historySegments:r.segments})):await invoke<LogSession[]>('session_log_list');if(!alive.current||n!==request.current)return;
            setSessions(rows);setSelected(old=>rows.some(s=>s.id===old)?old:'');
        }catch(e){if(alive.current&&n===request.current){setSessions([]);setSelected('');setError(errorText(e))}}
        finally{if(alive.current&&n===request.current)setBusy(false)}
    }
    async function read(){
        if(!selected||busy)return;
        const id=selected,n=++request.current;setBusy(true);setError('');clearView();
        try{const value=await invoke<LogSnapshot>(historyMode?'historical_log_snapshot':'session_log_snapshot',{sessionId:id});
            if(!alive.current||n!==request.current)return;
            if(!validSnapshot(value,id))throw Error('선택 세션의 기록 범위를 확인할 수 없습니다.');
            setSnapshot(value);
        }catch(e){if(alive.current&&n===request.current)setError(errorText(e))}
        finally{if(alive.current&&n===request.current)setBusy(false)}
    }
    useEffect(()=>{
        alive.current=true;const prev=document.activeElement as HTMLElement|null;
        root.current?.focus();void loadSessions(false);void invoke<boolean>('historical_log_supported').then(v=>{if(alive.current)setHistoryAvailable(v)}).catch(()=>{});
        return ()=>{alive.current=false;request.current++;cancelSearch();requestAnimationFrame(()=>prev?.focus())}
    },[]);
    // If window loses focus, clear sensitive snapshot and cancel pending local
    // reads. The owner may explicitly reload on return; no background polling.
    useEffect(()=>{
      const hide=()=>{request.current++;clearView();setBusy(false)};
      const onVisibility=()=>{if(document.visibilityState==='hidden')hide()};
      window.addEventListener('blur',hide);document.addEventListener('visibilitychange',onVisibility);
      return ()=>{window.removeEventListener('blur',hide);document.removeEventListener('visibilitychange',onVisibility)}
    },[]);
    function find(direction:SearchOptions['direction'],strict:boolean){
        cancelSearch();
        if(!snapshot||!query){setHit(null);setSearchStatus('');return}
        const token=searchGeneration.current;let w:Worker;
        try{w=new Worker(new URL('./terminalSearch.worker.ts',import.meta.url),{type:'module'})}
        catch{setHit(null);setSearchStatus('검색 작업을 시작할 수 없습니다.');return}
        searchWorker.current=w;setSearchStatus('검색 중…');
        function finish(msg:string,next:Hit|null){if(!alive.current||token!==searchGeneration.current)return;cancelSearch();setHit(next);setSearchStatus(msg)}
        searchTimer.current=window.setTimeout(()=>finish('정규식 검색 시간이 초과되었습니다.',null),SEARCH_TIMEOUT);
        w.onerror=()=>finish('검색 오류',null);
        w.onmessage=(event:MessageEvent<SearchResult>)=>{const result=event.data;
            if(result.error)finish(result.error,null);
            else if(!result.hit)finish('검색 결과 없음',null);
            else finish(result.hit.index+' / '+result.total,result.hit)
        };
        const options:SearchOptions={query,regex,matchCase,direction,strict:strict&&!!hit,anchor:strict&&hit?{group:hit.group,offset:hit.start}:{group:direction==='next'?0:snapshot.lines.length,offset:0}};
        w.postMessage({lines:snapshot.lines,options});
    }
    useEffect(()=>{
        if(!query||!snapshot){cancelSearch();setHit(null);setSearchStatus('');return}
        const delay=window.setTimeout(()=>find('next',false),160);
        return ()=>{window.clearTimeout(delay);cancelSearch()}
    },[query,regex,matchCase,snapshot]);
    useEffect(()=>{if(hit)resultRow.current?.scrollIntoView({block:'nearest'})},[hit]);
    return <div className="modal session-log-overlay utility-window-overlay" data-utility-kind="log" data-utility-mode={chrome.mode}><div className="session-log-panel" data-tac-task-window={chrome.mode} ref={root} tabIndex={-1} role="dialog" aria-modal={chrome.mode!=="minimized"} aria-labelledby={heading} onKeyDown={event=>{
        if(event.key==='Escape'){event.preventDefault();event.stopPropagation();onClose()}
        if(event.key==='Tab'&&chrome.mode!=='minimized'){const items=Array.from(root.current?.querySelectorAll<HTMLElement>('button:not([disabled]),input:not([disabled]),select:not([disabled]),[tabindex="0"]')||[]).filter(el=>el.getClientRects().length>0);
          if(items.length&&(event.shiftKey&&document.activeElement===items[0]||!event.shiftKey&&document.activeElement===items.at(-1))){event.preventDefault();(event.shiftKey?items.at(-1):items[0])?.focus()}}
    }}>
      <header className="modal-head" data-tac-task-title onDoubleClick={chrome.titleDoubleClick}><div><h2 id={heading}>세션 로그</h2><small className="muted">최근 기록 스트림 · 읽기 전용</small></div><UtilityWindowControls chrome={chrome}/><button type="button" className="icon" aria-label="로그 보기 닫기" title="닫기" onClick={onClose}>×</button></header>
      {historyAvailable&&<div className="session-log-toolbar history-probe-toolbar"><button type="button" className="light-btn history-mode-toggle" aria-pressed={historyMode} disabled={busy} onClick={()=>{setHistoryMode(!historyMode);setSelected('');void loadSessions(!historyMode)}}>{historyMode?'최근 세션':'보관 기록'}</button>{historyMode&&<span className="muted">보호된 종료 기록 · 읽기 전용</span>}</div>}
      <div className="session-log-toolbar"><select ref={list} aria-label="기록 세션 선택" value={selected} disabled={busy} onChange={event=>{request.current++;clearView();setSelected(event.target.value);setError('')}}>
        <option value="">기록 세션 선택</option>{sessions.map(s=><option key={s.id} value={s.id}>{historyMode?`${s.historySegments??0}개 기록 · ${(s.historyBytes??0).toLocaleString()} B`:`${s.host}:${s.port}`} · {labelState(s.state,s.recording)} · {s.id.slice(0,8)}</option>)}
      </select><button type="button" className="light-btn" disabled={busy} onClick={()=>void loadSessions()}>목록 새로고침</button><button type="button" className="primary" disabled={!selected||busy} onClick={()=>void read()}>{snapshot?'기록 새로고침':'기록 보기'}</button></div>
      <p className="session-log-note">미저장 기록은 제외됩니다. 민감정보가 남을 수 있으니 민감 작업 시 기록을 중지하세요.</p>
      {error&&<p role="alert" className="session-log-notice">{error}</p>}
      {snapshot?<><div className="session-log-meta"><span>{labelState(snapshot.state,snapshot.recording)}</span><span>표시 {snapshot.lines.length}줄 · 기록 {snapshot.totalBytes.toLocaleString()}바이트{snapshot.truncated?' · 일부 이전 내용 생략':''}</span></div>
        <div className="session-log-toolbar session-log-search" role="search"><input aria-label="기록 텍스트 검색" placeholder="검색어" value={query} maxLength={MAX_QUERY} onChange={e=>setQuery(e.target.value)} onKeyDown={e=>{if(e.key==='Enter'){e.preventDefault();find(e.shiftKey?'previous':'next',true)}}} spellCheck={false} autoComplete="off"/>
          <button type="button" aria-pressed={matchCase} title="대소문자 구분" aria-label="대소문자 구분" onClick={()=>setMatchCase(!matchCase)}>Aa</button><button type="button" aria-pressed={regex} aria-label="정규식" title="정규식" onClick={()=>setRegex(!regex)}>.*</button>
          <button type="button" aria-label="이전 검색 결과" disabled={!query} onClick={()=>find('previous',true)}>↑</button><button type="button" aria-label="다음 검색 결과" disabled={!query} onClick={()=>find('next',true)}>↓</button><span role="status" aria-live="polite">{searchStatus}</span></div>
        <div className="session-log-lines" tabIndex={0} aria-label="선택 세션 최근 기록">{snapshot.lines.length===0?<p>현재 기록된 출력이 없습니다.</p>:snapshot.lines.map((line,i)=><div className="session-log-line" key={i} ref={hit?.group===i?resultRow:undefined}><span className="session-log-num" aria-hidden="true">{i+1}</span><span>{hit?.group===i?<>{line.slice(0,hit.start)}<mark>{line.slice(hit.start,hit.end)}</mark>{line.slice(hit.end)}</>:line||' '}</span></div>)}</div></>:<div className="session-log-empty">{busy?'기록 확인 중…':'세션 선택'}</div>}
      <div className="session-log-footer"><span>내보내기 및 삭제는 아직 제공하지 않습니다.</span><button type="button" className="light-btn" onClick={onClose}>닫기</button></div>
    </div></div>
}
