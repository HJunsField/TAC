import {pendingEofPlan} from './pendingEofPolicy';
import {newBellGate,acceptBell,reconcileBell,clearBell,finishBell,visibleBell,type BellContext,type BellCue} from './visualBellPolicy';
import './visualBell.css';
import {useEffect,useRef,useState} from 'react';
import TerminalSearch from './TerminalSearch';
import {OPEN_TERMINAL_SEARCH} from './terminalSearchEvents';
import {invoke} from '@tauri-apps/api/core';
import {Terminal} from '@xterm/xterm';
import {FitAddon} from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import type {Tab,View,Pull} from './types';
import {errorText,stateEqual,sleep} from './types';
import {xtermPalette,type Palette} from './appearance';
import PasteReview,{type Review} from './PasteReview';
import {stageCompose,canCommitCompose,validComposeText,type ComposeRequest,type ComposeTarget} from './snippetCompose';
import {inspectPaste,copyBounded,readClipboard,writeClipboard,clipboardEventAllowed,isFixtureClipboard,seedFixtureClipboard,fixtureClipboardEquals} from './terminalClipboard';

let mainBellGate=newBellGate();
let mainBellUi:{host:HTMLElement;cue:BellCue;timer:ReturnType<typeof setTimeout>}|null=null;
function dropBellUi(){if(!mainBellUi)return;clearTimeout(mainBellUi.timer);delete mainBellUi.host.dataset.visualBell;mainBellUi=null}
function syncBellUi(){if(mainBellUi&&(!mainBellGate.cue||mainBellGate.cue.instanceId!==mainBellUi.cue.instanceId||mainBellGate.cue.token!==mainBellUi.cue.token))dropBellUi()}
function clearMainBell(instanceId:string){mainBellGate=clearBell(mainBellGate,instanceId);syncBellUi()}
function showMainBell(host:HTMLElement,ctx:BellContext):boolean{
 const next=acceptBell(mainBellGate,ctx,performance.now());mainBellGate=next.gate;syncBellUi();
 if(!next.accepted)return false;
 const cue=next.accepted;dropBellUi();host.dataset.visualBell='yes';
 const timer=setTimeout(()=>{if(mainBellUi?.cue.instanceId!==cue.instanceId||mainBellUi.cue.token!==cue.token)return;mainBellGate=finishBell(mainBellGate,cue.instanceId,cue.token,performance.now());mainBellGate=clearBell(mainBellGate,cue.instanceId);syncBellUi()},Math.max(0,Math.min(180,cue.until-performance.now())));
 mainBellUi={host,cue,timer};return true;
}

const MAX_INPUT=16*1024, MAX_QUEUED=128*1024;
export default function TerminalView({tab,active,visible,onState,onError,onOwner,onLog,palette,onAppearanceRevision,fixtureMode,composeRequest,onComposeStage,visualBellMain=false}:{visualBellMain?:boolean;composeRequest?:ComposeRequest|null;onComposeStage?:(token:number,accepted:boolean)=>void;fixtureMode:boolean;palette:Palette;onAppearanceRevision?:(revision:number)=>void;tab:Tab;active:boolean;visible:boolean;onState:(id:string,v:View)=>void;onError:(s:string)=>void;onOwner?:(id:string,owned:boolean)=>void;onLog?:(id:string,recording:boolean)=>void}){
    const el=useRef<HTMLDivElement>(null), termRef=useRef<Terminal|null>(null), activeRef=useRef(active), visibleRef=useRef(visible), stateRef=useRef(tab.state), notify=useRef(onError), stateCb=useRef(onState), ownerCb=useRef(onOwner), ownerRef=useRef(true),logCb=useRef(onLog);
    activeRef.current=active;visibleRef.current=visible;stateRef.current=tab.state;notify.current=onError;stateCb.current=onState;ownerCb.current=onOwner;logCb.current=onLog;
    const appearanceCb=useRef(onAppearanceRevision);appearanceCb.current=onAppearanceRevision;
    const paletteRef=useRef(palette);paletteRef.current=palette;
    const fitRef=useRef<()=>void>(()=>{});
    const bellSyncRef=useRef<()=>void>(()=>{}),bellEnabledRef=useRef(tab.terminalAppearance?.visualBell===true),bellMainRef=useRef(visualBellMain);bellEnabledRef.current=tab.terminalAppearance?.visualBell===true;bellMainRef.current=visualBellMain;
    useEffect(()=>bellSyncRef.current(),[active,visible,tab.state.kind,tab.terminalAppearance?.visualBell,visualBellMain]);
    const [searchOpen,setSearchOpen]=useState(false),[terminalMenu,setTerminalMenu]=useState<{x:number;y:number;copy:boolean;paste:boolean}|null>(null);const contextMenuRef=useRef<HTMLDivElement>(null);const menuAction=useRef<(action:"copy"|"paste"|"select"|"search",event:Event)=>void>(()=>{});
    const [review,setReview]=useState<Review|null>(null),reviewRef=useRef<Review|null>(null),fixtureRef=useRef(fixtureMode);
    fixtureRef.current=fixtureMode;
    const epoch=useRef(0),pendingRead=useRef<number|null>(null),confirmRef=useRef<(id:number,text:string)=>boolean|Promise<boolean>>(()=>false),composeStageRef=useRef<(req:ComposeRequest)=>boolean|Promise<boolean>>(()=>false),lastComposeToken=useRef<number|null>(null);
    const dismissReview=(focus=false)=>{epoch.current++;pendingRead.current=null;reviewRef.current=null;setReview(null);if(focus&&activeRef.current&&visibleRef.current&&ownerRef.current)requestAnimationFrame(()=>{if(activeRef.current&&visibleRef.current&&ownerRef.current)termRef.current?.focus()})};
    useEffect(()=>{if(!active||!visible||tab.state.kind!=='active'){dismissReview();setTerminalMenu(null)}},[active,visible,tab.state.kind]);
    useEffect(()=>{
        if(!el.current)return;
        const host=el.current;let dead=false;let drawing=false;let running=false;let queue:Uint8Array[]=[];let queued=0;
        const term=new Terminal({fontFamily:'Consolas, "Cascadia Mono", "DejaVu Sans Mono", monospace',fontSize:tab.terminalAppearance?.fontSize??13,scrollback:1500,lineHeight:(tab.terminalAppearance?.lineHeight??100)/100,cursorStyle:tab.terminalAppearance?.cursorStyle??'block',cursorBlink:tab.terminalAppearance?.cursorBlink??false,allowProposedApi:false,theme:tab.terminalAppearance?.palette??xtermPalette(paletteRef.current)});
        const fitter=new FitAddon();term.loadAddon(fitter);termRef.current=term;term.open(host);
        const bellInstance=crypto.randomUUID();let contextOwnerProven=false,bellOwnerProven=false,bellEvents=0,bellEligibleEvents=0,bellCueCount=0,utf8Lead=false,utf8Tail=false;
        const bellContext=():BellContext=>({enabled:bellEnabledRef.current,main:bellMainRef.current,ownerProven:bellOwnerProven&&ownerRef.current,activeSelected:activeRef.current,visible:visibleRef.current,stateActive:stateRef.current.kind==='active',documentVisible:document.visibilityState==='visible',windowFocused:document.hasFocus(),instanceId:bellInstance});
        const syncBell=()=>{mainBellGate=reconcileBell(mainBellGate,bellContext(),performance.now());syncBellUi()};bellSyncRef.current=syncBell;
        const bell=term.onBell(()=>{if(dead)return;const ctx=bellContext();if(document.documentElement.dataset.tacG03Test==='1'){bellEvents++;if(ctx.enabled&&ctx.main&&ctx.ownerProven&&ctx.activeSelected&&ctx.visible&&ctx.stateActive&&ctx.documentVisible&&ctx.windowFocused)bellEligibleEvents++}if(showMainBell(host,ctx)){const color=term.options.theme?.cursor;if(typeof color==='string'&&/^#[0-9a-fA-F]{6}$/.test(color))host.style.setProperty('--tac-bell-color',color);if(document.documentElement.dataset.tacG03Test==='1')bellCueCount++}});
        const clearOnBlur=()=>clearMainBell(bellInstance);window.addEventListener('blur',clearOnBlur);window.addEventListener('focus',syncBell);document.addEventListener('visibilitychange',syncBell);
        const osc52=term.parser.registerOscHandler(52,()=>true),osc8=term.parser.registerOscHandler(8,()=>true);
        async function drain(){
            if(running)return;running=true;
            try{while(!dead&&queue.length){
                if(stateRef.current.kind!=='active'||!ownerRef.current){queue=[];queued=0;notify.current('연결이 종료되어 대기 중 입력을 보내지 못했습니다.');break}
                try{await invoke('input_ssh',{sessionId:tab.id,bytes:Array.from(queue[0])});queued-=queue.shift()!.length}
                catch(e){if(errorText(e)==='command queue full'){await sleep(30)}else{queue=[];queued=0;notify.current(errorText(e));break}}
            }}finally{running=false}
        }
        const data=term.onData(str=>{
            if(stateRef.current.kind!=='active'||!activeRef.current||!visibleRef.current||!ownerRef.current||reviewRef.current)return;
            const bytes=new TextEncoder().encode(str);
            if(bytes.length+queued>MAX_QUEUED){notify.current('입력 대기열 한도 초과 — 이번 입력은 전송되지 않았습니다.');return}
            for(let i=0;i<bytes.length;i+=MAX_INPUT){const part=bytes.slice(i,i+MAX_INPUT);queue.push(part);queued+=part.length}
            void drain();
        });
        const canSelect=()=>!dead&&activeRef.current&&visibleRef.current&&ownerRef.current;
        const canInteract=()=>canSelect()&&stateRef.current.kind==='active';
        const openReview=(value:string)=>{
            if(!canInteract()||reviewRef.current||!value)return;
            const m=inspectPaste(value);if(!m.bounded){notify.current('붙여넣기 한도 초과 — 128KiB 이하로 나누세요.');return}
            const r={id:++epoch.current,text:value,title:tab.profile.name||tab.profile.host||'SSH'};
            reviewRef.current=r;setSearchOpen(false);setReview(r);
        };
        const requestPaste=()=>{
            if(!canInteract()||reviewRef.current||pendingRead.current!==null)return;
            const ticket=++epoch.current;pendingRead.current=ticket;
            void readClipboard(fixtureRef.current).then(value=>{
                if(pendingRead.current===ticket&&epoch.current===ticket&&canInteract())openReview(value)
            }).catch(()=>{if(pendingRead.current===ticket&&canInteract())notify.current('클립보드를 읽을 수 없습니다. 운영체제 붙여넣기를 사용하세요.')})
            .finally(()=>{if(pendingRead.current===ticket)pendingRead.current=null});
        };
        const composeTarget=(currentEpoch:number,ownReview=false):ComposeTarget=>({sessionId:tab.id,epoch:currentEpoch,state:stateRef.current.kind,owned:ownerRef.current,active:activeRef.current,visible:visibleRef.current,queueBusy:running||queued>0,reviewOpen:ownReview?false:!!reviewRef.current||pendingRead.current!==null});
        // One explicit snippet input click; no clipboard, Enter, review UI or execution automation.
        composeStageRef.current=async req=>{
            if(req.sessionId!==tab.id||!canInteract()||document.visibilityState!=='visible')return false;
            const next=epoch.current+1,draft=stageCompose(req.selected,composeTarget(next));
            if(!draft||!validComposeText(draft.text)||!inspectPaste(draft.text).valid)return false;
            epoch.current=next;
            try{
                const fresh=await invoke<{revision:number;id:string;generation:string;body:string}>('snippet_read',{req:{expectedRevision:draft.catalogRevision,id:draft.snippetId,generation:draft.generation}});
                if(!canInteract()||document.visibilityState!=='visible'||fresh.id!==draft.snippetId||fresh.generation!==draft.generation||fresh.body!==draft.text||!canCommitCompose(draft,composeTarget(epoch.current),fresh.revision,draft.text,true)||inspectPaste(draft.text).bytes+12+queued>MAX_QUEUED)return false;
                dismissReview(true);setSearchOpen(false);term.paste(draft.text);return true;
            }catch{return false}
        };        confirmRef.current=async(id,text)=>{
            const r=reviewRef.current;if(!canInteract()||r?.id!==id||!inspectPaste(text).valid)return false;
            if(inspectPaste(text).bytes+12+queued>MAX_QUEUED)return false;
            if(r.compose){const draft=r.compose;if(!validComposeText(text)||!canCommitCompose(draft,composeTarget(epoch.current,true),draft.catalogRevision,text,true))return false;
                try{const fresh=await invoke<{revision:number;id:string;generation:string}>('snippet_read',{req:{expectedRevision:draft.catalogRevision,id:draft.snippetId,generation:draft.generation}});if(reviewRef.current!==r||!canInteract()||fresh.id!==draft.snippetId||fresh.generation!==draft.generation||!canCommitCompose(draft,composeTarget(epoch.current,true),fresh.revision,text,true)||inspectPaste(text).bytes+12+queued>MAX_QUEUED)return false}catch{return false}
            }
            dismissReview(true);
            term.paste(text); // xterm owns bracket mode and CR/LF conversion
            return true
        };
        const paste=(ev:ClipboardEvent)=>{
            ev.preventDefault();ev.stopImmediatePropagation();
            if(!canInteract()||reviewRef.current||pendingRead.current!==null||!clipboardEventAllowed(ev,fixtureRef.current))return;
            // Synthetic fixture event contains only generated DataTransfer, never OS clipboard.
            const value=ev.clipboardData?.getData('text/plain')||'';openReview(value);
        };
        const copy=(ev:ClipboardEvent)=>{
            ev.preventDefault();ev.stopImmediatePropagation();
            if(!canSelect()||reviewRef.current||!clipboardEventAllowed(ev,fixtureRef.current))return;
            const text=term.getSelection();if(!text)return;
            if(!copyBounded(text)){notify.current('복사 한도 초과 — 128KiB 이하로 나누세요.');return}
            if(isFixtureClipboard(fixtureRef.current)){void writeClipboard(text,fixtureRef.current);return}
            try{if(ev.clipboardData)ev.clipboardData.setData('text/plain',text)}catch{notify.current('클립보드에 복사할 수 없습니다.')}
        };
        host.addEventListener('paste',paste,true);host.addEventListener('copy',copy,true);
        let fontChain:Promise<void>=Promise.resolve(),fontPending=0,fontSynced=false;
        const fontStep=(step:number)=>{
            if(dead||!activeRef.current||!visibleRef.current||!ownerRef.current||fontPending>=20)return;
            fontPending++;fontChain=fontChain.then(async()=>{
                if(dead||!ownerRef.current)return;
                const size=await invoke<number>('terminal_font_step',{sessionId:tab.id,step});
                if(!dead&&ownerRef.current){term.options.fontSize=size;fit()}
            }).catch(e=>{if(!dead&&ownerRef.current)notify.current(errorText(e))}).finally(()=>{fontPending--});
        };
        const wheel=(ev:WheelEvent)=>{
            if(!activeRef.current||!visibleRef.current||!ownerRef.current||!(ev.ctrlKey||ev.metaKey)||ev.deltaY===0)return;
            ev.preventDefault();fontStep(ev.deltaY<0?1:-1);
        };
        host.addEventListener('wheel',wheel,{passive:false});
        const openSearch=()=>{if(activeRef.current&&visibleRef.current&&ownerRef.current){setSearchOpen(true);host.parentElement?.querySelector<HTMLInputElement>('.terminal-search-dock input')?.focus()}};
        const showContext=(x:number,y:number)=>{if(!canSelect()||!contextOwnerProven||reviewRef.current)return;setTerminalMenu({x:Math.max(0,Math.min(x,innerWidth-174)),y:Math.max(0,Math.min(y,innerHeight-148)),copy:!!term.getSelection(),paste:canInteract()})};
        const contextEvent=(ev:MouseEvent)=>{ev.preventDefault();ev.stopPropagation();if(ev.isTrusted||isFixtureClipboard(fixtureRef.current))showContext(ev.clientX,ev.clientY)};
        const outsideContext=(ev:PointerEvent)=>{if(!contextMenuRef.current?.contains(ev.target as Node))setTerminalMenu(null)};
        const blurContext=()=>setTerminalMenu(null);
        menuAction.current=(action,event)=>{setTerminalMenu(null);if(!canSelect()||!contextOwnerProven||reviewRef.current||!clipboardEventAllowed(event,fixtureRef.current))return;if(action==="paste"){if(canInteract())requestPaste();return}if(action==="copy"){const text=term.getSelection();if(!text)return;if(!copyBounded(text)){notify.current("복사 한도 초과 — 128KiB 이하로 나누세요.");return}void writeClipboard(text,fixtureRef.current).catch(()=>notify.current("클립보드에 복사할 수 없습니다."));return}if(action==="select")term.selectAll();else openSearch()};
        host.addEventListener("contextmenu",contextEvent);document.addEventListener("pointerdown",outsideContext,true);window.addEventListener("blur",blurContext);
        const searchKey=(ev:KeyboardEvent)=>{
            const key=ev.key.toLowerCase();if((ev.key==='ContextMenu'||ev.shiftKey&&ev.key==='F10')&&canSelect()){ev.preventDefault();ev.stopImmediatePropagation();const r=host.getBoundingClientRect();showContext(r.left+12,r.top+12);return}
            if((ev.ctrlKey||ev.metaKey)&&ev.shiftKey&&!ev.altKey&&(key==='c'||key==='v')){
                ev.preventDefault();ev.stopImmediatePropagation();
                if(ev.repeat||!(key==='v'?canInteract():canSelect())||reviewRef.current||!clipboardEventAllowed(ev,fixtureRef.current))return;
                if(key==='v'){requestPaste();return}
                const selected=term.getSelection();if(!selected)return;
                if(!copyBounded(selected)){notify.current('복사 한도 초과 — 128KiB 이하로 나누세요.');return}
                void writeClipboard(selected,fixtureRef.current).catch(()=>{if(canInteract())notify.current('클립보드에 복사할 수 없습니다. 운영체제 복사를 사용하세요.')});return
            }
            if((ev.ctrlKey||ev.metaKey)&&!ev.altKey&&!ev.shiftKey&&ev.key==='0'&&activeRef.current&&visibleRef.current&&ownerRef.current){ev.preventDefault();ev.stopImmediatePropagation();fontStep(0);return}
            if((ev.ctrlKey||ev.metaKey)&&!ev.altKey&&!ev.shiftKey&&ev.key.toLowerCase()==='f'&&activeRef.current&&visibleRef.current&&ownerRef.current){ev.preventDefault();ev.stopImmediatePropagation();openSearch()}
        };
        host.addEventListener(OPEN_TERMINAL_SEARCH,openSearch);
        host.addEventListener('keydown',searchKey,true);
        let lastCols=0,lastRows=0,resizeTimer=0;
        function fit(){
            if(dead||!ownerRef.current||!visibleRef.current||!host.clientWidth||!host.clientHeight)return;
            const proposed=fitter.proposeDimensions();if(!proposed||!Number.isFinite(proposed.cols)||!Number.isFinite(proposed.rows))return;
            const cols=Math.max(2,Math.min(1000,proposed.cols)),rows=Math.max(2,Math.min(1000,proposed.rows));
            if(term.cols!==cols||term.rows!==rows)term.resize(cols,rows);
            if(stateRef.current.kind==='active'&&(cols!==lastCols||rows!==lastRows)){
                lastCols=cols;lastRows=rows;clearTimeout(resizeTimer);resizeTimer=window.setTimeout(()=>{
                   invoke('resize_ssh',{sessionId:tab.id,cols,rows}).catch(e=>{lastCols=0;lastRows=0;notify.current(errorText(e))});
                },35);
            }
        }
        fitRef.current=fit;const observer=new ResizeObserver(fit);observer.observe(host);fit();
        // Only the debug native selftest can enable these fixture-only handlers.
        // They exercise the same xterm input handler and inspect the real buffer.
                const fixtureSeed=(ev:Event)=>{if(isFixtureClipboard(fixtureRef.current))seedFixtureClipboard((ev as CustomEvent<string>).detail,fixtureRef.current)};
        host.addEventListener('tac-g03-fixture-clipboard',fixtureSeed);
        const testInput=(ev:Event)=>{
            if(document.documentElement.dataset.tacG03Test!=='1')return;
            const e=ev as CustomEvent<string>;
            if(e.detail==='G03-UI-echo'||e.detail==='G03-CHILD-echo'||e.detail==='G03-LOG-PAUSED'||e.detail==='G03-LOG-RESUMED'||e.detail==='G03-INTERACTIVE-ECHO'||e.detail==='G03-KO-입력'||(isFixtureClipboard(fixtureRef.current)&&(e.detail==='G03-BRACKET-ON'||e.detail==='G03-OSC-CHECK'||e.detail==='G03-LOG-SECRET'||e.detail==='G03-LOG-BOUNDS')))term.input(e.detail,true)
        };
        const testQuery=(ev:Event)=>{
            if(document.documentElement.dataset.tacG03Test!=='1')return;
            const e=ev as CustomEvent<{font?:number,contains?:boolean,cols?:number,rows?:number,remoteResize?:boolean,childContains?:boolean,logPaused?:boolean,logResumed?:boolean,termObserved?:string,interactiveEcho?:boolean;searchFixtureSelected?:boolean;termBg?:string;termForeground?:string;termAnsi?:Array<string|undefined>;clipboardCopied?:boolean;clipboardSentinel?:boolean;pasteSingle?:boolean;pasteBracket?:boolean;snippetInserted?:boolean;pasteCancelled?:boolean;pasteUnsafe?:boolean;ctrlC?:boolean;oscVisible?:boolean;bracketMode?:boolean}>;
            e.detail.searchFixtureSelected=term.getSelection()==='G03-UI-echo';e.detail.font=term.options.fontSize;Object.assign(e.detail,{lineHeight:term.options.lineHeight,cursorStyle:term.options.cursorStyle,cursorBlink:term.options.cursorBlink});e.detail.termBg=term.options.theme?.background;e.detail.termForeground=term.options.theme?.foreground;e.detail.termAnsi=['black','red','green','yellow','blue','magenta','cyan','white','brightBlack','brightRed','brightGreen','brightYellow','brightBlue','brightMagenta','brightCyan','brightWhite'].map(k=>(term.options.theme as Record<string,string>|undefined)?.[k]);e.detail.cols=term.cols;e.detail.rows=term.rows;
            const lines=Array.from({length:term.buffer.active.length},(_,i)=>term.buffer.active.getLine(i)?.translateToString());e.detail.contains=lines.some(l=>l?.includes('G03-UI-echo'));e.detail.remoteResize=lines.some(l=>l?.includes('G03-R '+term.cols+'x'+term.rows));e.detail.childContains=lines.some(l=>l?.includes('G03-CHILD-echo'));Object.assign(e.detail,{secretEcho:lines.some(l=>l?.includes("G03-REDACTION"))});e.detail.logPaused=lines.some(l=>l?.includes('G03-LOG-PAUSED'));e.detail.logResumed=lines.some(l=>l?.includes('G03-LOG-RESUMED'));e.detail.termObserved=lines.map(l=>l?.match(/G03 TERM (xterm-256color|xterm|vt100|vt220|linux)/)?.[1]).find(Boolean);e.detail.interactiveEcho=lines.join('').includes('fixture-interactive-secret;fixture-label;fixture-interactive-secret-long');
            Object.assign(e.detail,{bellEvents,bellEligibleEvents,bellCueCount,visualBellEnabled:bellEnabledRef.current,bellFocus:document.hasFocus(),bellDocVisible:document.visibilityState==='visible',bellOwnerProven,visualBellActive:!!visibleBell(mainBellGate,bellContext(),performance.now()),utf8Lead,utf8Tail,utf8Exact:lines.some(l=>l?.includes('G03-UTF8-한글 자료 끝')&&!l.includes('\ufffd')),koInputExact:lines.some(l=>l?.includes('G03-KO-입력')&&!l.includes('\ufffd'))});
            e.detail.clipboardCopied=fixtureClipboardEquals('G03-UI-echo',fixtureRef.current);e.detail.clipboardSentinel=fixtureClipboardEquals('G03-CLIPBOARD-SENTINEL',fixtureRef.current);
            const rendered=lines.join('');e.detail.snippetInserted=rendered.includes('G03-SNIPPET-INSERT-OK');e.detail.pasteSingle=rendered.includes('G03-PASTE-SINGLE-OK');e.detail.pasteBracket=rendered.includes('G03-PASTE-BRACKET-OK');e.detail.pasteCancelled=rendered.includes('G03-PASTE-CANCEL');e.detail.pasteUnsafe=rendered.includes('G03-PASTE-UNSAFE');e.detail.ctrlC=rendered.includes('G03-CTRL-C-OK');e.detail.oscVisible=rendered.includes('G03-OSC-VISIBLE');e.detail.bracketMode=term.modes.bracketedPasteMode;
        };
        host.addEventListener('tac-g03-fixture-input',testInput);host.addEventListener('tac-g03-fixture-query',testQuery);
        let eofTimer:ReturnType<typeof setTimeout>|null=null,eofWake:(()=>void)|null=null;
        function clearEofWait(){if(eofTimer!==null){clearTimeout(eofTimer);eofTimer=null}const wake=eofWake;eofWake=null;wake?.()}
        function waitForEof(delay:number){return new Promise<void>(resolve=>{if(dead){resolve();return}eofWake=resolve;eofTimer=setTimeout(clearEofWait,delay)})}
        async function consume(){
            let eofSince:number|null=null,eofNotified=false, ack:number|null=null, blocked=false;
            while(!dead){
                try{
                    const p:Pull=await invoke<Pull>('poll_ssh',{sessionId:tab.id,ack});if(dead)break;
                    appearanceCb.current?.(p.appearance_revision);contextOwnerProven=p.owned;const proven=p.owned&&p.state.kind==='active';if(bellOwnerProven!==proven){bellOwnerProven=proven;syncBell()}if(ownerRef.current!==p.owned){ownerRef.current=p.owned;fontSynced=false;if(p.owned)fit();else{setSearchOpen(false);setTerminalMenu(null);dismissReview()}}if(p.owned&&!fontSynced){fontSynced=true;term.options.fontSize=p.font_size;fit()}ownerCb.current?.(tab.id,p.owned);logCb.current?.(tab.id,p.recording);
                    if(!p.owned){await sleep(250);continue}
                    if(p.blocked){if(!blocked)notify.current('Detached replay buffer full; close the child to return and resume output without loss.');blocked=true;await sleep(150);continue}blocked=false;
                    if(!stateEqual(stateRef.current,p.state)){stateRef.current=p.state;stateCb.current(tab.id,p.state);if(p.state.kind==='active')fit()}
                    if(p.bytes.length){if(document.documentElement.dataset.tacG03Test==='1'){if(p.bytes.length===1&&p.bytes[0]===0xed)utf8Lead=true;if(p.bytes.length===2&&p.bytes[0]===0x95&&p.bytes[1]===0x9c)utf8Tail=true}drawing=true;await new Promise<void>(resolve=>term.write(Uint8Array.from(p.bytes),()=>resolve()));drawing=false}
                    if(p.sequence!==null)ack=p.sequence;
                    if(p.eof){if(p.state.kind==='closed'||p.state.kind==='failed'||p.state.kind==='approval')break;if(eofSince===null)eofSince=performance.now();const next=pendingEofPlan(performance.now()-eofSince,eofNotified);if(next.notify){eofNotified=true;notify.current('연결 종료 확인 중')}await waitForEof(next.delay)}else{eofSince=null;eofNotified=false}
                }catch(e){if(!dead){ownerRef.current=false;contextOwnerProven=false;bellOwnerProven=false;clearMainBell(bellInstance);dismissReview();notify.current(errorText(e))}break}
            }
        }
        void consume();
        return ()=>{dead=true;bellOwnerProven=false;bell.dispose();clearMainBell(bellInstance);bellSyncRef.current=()=>{};window.removeEventListener('blur',clearOnBlur);window.removeEventListener('focus',syncBell);document.removeEventListener('visibilitychange',syncBell);host.style.removeProperty('--tac-bell-color');clearEofWait();queue=[];queued=0;clearTimeout(resizeTimer);observer.disconnect();host.removeEventListener('contextmenu',contextEvent);document.removeEventListener('pointerdown',outsideContext,true);window.removeEventListener('blur',blurContext);menuAction.current=()=>{};host.removeEventListener('paste',paste,true);host.removeEventListener('copy',copy,true);host.removeEventListener('tac-g03-fixture-clipboard',fixtureSeed);epoch.current++;pendingRead.current=null;reviewRef.current=null;confirmRef.current=()=>false;composeStageRef.current=()=>false;host.removeEventListener('wheel',wheel);host.removeEventListener(OPEN_TERMINAL_SEARCH,openSearch);host.removeEventListener('keydown',searchKey,true);
            host.removeEventListener('tac-g03-fixture-input',testInput);host.removeEventListener('tac-g03-fixture-query',testQuery);
            data.dispose();osc52.dispose();osc8.dispose();if(drawing){setTimeout(()=>term.dispose(),200)}else term.dispose();termRef.current=null;
        };
    },[tab.id]);
    useEffect(()=>{if(composeRequest&&composeRequest.sessionId===tab.id&&lastComposeToken.current!==composeRequest.token){lastComposeToken.current=composeRequest.token;void Promise.resolve(composeStageRef.current(composeRequest)).then(accepted=>onComposeStage?.(composeRequest.token,accepted),()=>onComposeStage?.(composeRequest.token,false))}},[composeRequest,tab.id,onComposeStage]);
    useEffect(()=>{if(termRef.current)termRef.current.options.theme=tab.terminalAppearance?.palette??xtermPalette(palette)},[palette]);
    useEffect(()=>{if(visible){requestAnimationFrame(()=>{fitRef.current();if(active&&!searchOpen&&!reviewRef.current)termRef.current?.focus()})}},[active,visible,searchOpen]);
    useEffect(()=>{if(terminalMenu)contextMenuRef.current?.querySelector<HTMLButtonElement>("button:not([disabled])")?.focus()},[terminalMenu]);
    return <><TerminalSearch terminal={termRef} active={active} visible={visible} open={searchOpen} onClose={()=>setSearchOpen(false)}/><div className="terminal-host" ref={el}/>{terminalMenu&&active&&visible&&<div ref={contextMenuRef} className="tree-context-menu terminal-context-menu" role="menu" aria-label="터미널 작업" style={{left:terminalMenu.x,top:terminalMenu.y}} onContextMenu={e=>e.preventDefault()} onPointerDown={e=>e.stopPropagation()} onKeyDown={e=>{if(e.key==="Escape"){e.preventDefault();setTerminalMenu(null);termRef.current?.focus()}else if(e.key==="ArrowDown"||e.key==="ArrowUp"){e.preventDefault();const buttons=Array.from(contextMenuRef.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])")??[]),i=buttons.indexOf(document.activeElement as HTMLButtonElement);buttons[(i+(e.key==="ArrowDown"?1:-1)+buttons.length)%buttons.length]?.focus()}}}><button role="menuitem" disabled={!terminalMenu.copy} onClick={e=>menuAction.current("copy",e.nativeEvent)}>복사</button><button role="menuitem" disabled={!terminalMenu.paste} onClick={e=>menuAction.current("paste",e.nativeEvent)}>붙여넣기</button><button role="menuitem" onClick={e=>menuAction.current("select",e.nativeEvent)}>전체 선택</button><button role="menuitem" onClick={e=>menuAction.current("search",e.nativeEvent)}>검색</button></div>}{review&&active&&visible&&<PasteReview key={review.id} review={review} onCancel={()=>dismissReview(true)} onConfirm={(id,text)=>confirmRef.current(id,text)}/>}</>;
}