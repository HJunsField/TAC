import React,{useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText,sleep} from './types';
type PromptView={id:string;name:string;instructions:string;round:number;prompts:{text:string;echo:boolean}[]};
export default function KeyboardPromptDialog({sessionId,onError}:{sessionId:string;onError:(error:string)=>void}){
    const [prompt,setPrompt]=useState<PromptView|null>(null),[epoch,setEpoch]=useState(0),[busy,setBusy]=useState(false);
    const err=useRef(onError);err.current=onError;
    useEffect(()=>{
        let dead=false;
        setPrompt(null);
        async function waitPrompt(){
            while(!dead){
                try{const result=await invoke<PromptView|null>('keyboard_prompt',{sessionId});if(dead)return;if(result){setPrompt(result);return}}
                catch(e){if(!dead)err.current(errorText(e));return}
                await sleep(120);
            }
        }
        void waitPrompt();return()=>{dead=true}
    },[sessionId,epoch]);
    async function answer(ev:React.FormEvent<HTMLFormElement>){
        ev.preventDefault();if(!prompt||busy)return;
        const form=ev.currentTarget;
        const answers=prompt.prompts.map((_,i)=>{
            const field=form.elements.namedItem('answer_'+i) as HTMLInputElement;
            const value=field.value;field.value='';return value;
        });
        setBusy(true);
        try{await invoke('keyboard_answer',{sessionId,promptId:prompt.id,answers});setPrompt(null);setEpoch(i=>i+1)}
        catch(e){err.current(errorText(e))}
        finally{answers.fill('');setBusy(false)}
    }
    async function cancel(){
        if(busy)return;setBusy(true);
        try{await invoke('cancel_ssh',{sessionId});setPrompt(null)}
        catch(e){err.current(errorText(e))}
        finally{setBusy(false)}
    }
    if(!prompt)return null;
    return <div className="trust-overlay"><form key={prompt.id} className="trust-dialog keyboard-dialog" onSubmit={answer} role="dialog" aria-modal="true" aria-label="SSH 서버 인증" data-round={prompt.round} data-prompt-id={prompt.id}>
        <div className="modal-head"><h2>서버 인증</h2><span className="badge">{prompt.round}단계</span></div>
        {prompt.name&&<h3 className="keyboard-name">{prompt.name}</h3>}
        {prompt.instructions&&<p className="keyboard-instructions">{prompt.instructions}</p>}
        {prompt.prompts.map((p,i)=><label key={i} className="keyboard-prompt">{p.text}<input name={'answer_'+i} type={p.echo?'text':'password'} maxLength={4096} autoComplete="off" autoFocus={i===0}/></label>)}
        <div className="actions"><button type="button" className="light-btn keyboard-cancel" disabled={busy} onClick={()=>void cancel()}>취소</button><button type="submit" className="primary keyboard-answer" disabled={busy}>확인</button></div>
    </form></div>
}