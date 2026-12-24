
import {useEffect,useRef,useState,useCallback} from 'react';
import type {CSSProperties} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {errorText} from './types';
export const fields=[['bg','작업 공간 배경'],['panel','패널 배경'],['bar','도구·상태바 배경'],['field','입력 필드'],['line','구분선'],['text','기본 글자'],['muted','보조 글자'],['accent','강조색'],['select','선택된 항목'],['hover','호버 배경'],['terminal','터미널 배경'],['termtext','터미널 출력'],['termPrompt','터미널 프롬프트'],['termDim','터미널 보조 글자'],['termBlue','터미널 강조']] as const;
export type ColorKey=typeof fields[number][0];export type Palette=Record<ColorKey,string>;export type Base='dark'|'light';
export type Mode='system'|Base|'custom';export type Theme={id:string;name:string;base:Base;colors:Palette};
export type Prefs={mode:Mode;activeId:string|null;themes:Theme[]};export type Snapshot={revision:number;prefs:Prefs};
export const palettes:Record<Base,Palette>={
dark:{bg:'#171b21',panel:'#20252c',bar:'#1b2027',field:'#171c22',line:'#363d47',text:'#e2e7eb',muted:'#a0aab7',accent:'#93c5b0',select:'#30463e',hover:'#303740',terminal:'#11161b',termtext:'#d3dfdc',termPrompt:'#a5ddbc',termDim:'#a2b3bd',termBlue:'#aac9eb'},
light:{bg:'#ffffff',panel:'#f9f7f2',bar:'#f1eee6',field:'#ffffff',line:'#d7d3ca',text:'#292b2e',muted:'#55585b',accent:'#41464b',select:'#e5e6e7',hover:'#eeeeef',terminal:'#162025',termtext:'#e8efec',termPrompt:'#a5ddbc',termDim:'#a2b3bd',termBlue:'#aac9eb'}};
export const initial:Snapshot={revision:0,prefs:{mode:'dark',activeId:null,themes:[]}};
export const validHex=(s:string)=>/^#[0-9a-fA-F]{6}$/.test(s);
const rgb=(s:string)=>[1,3,5].map(i=>parseInt(s.slice(i,i+2),16));
const luminance=(s:string)=>rgb(s).map(v=>{const x=v/255;return x<=.04045?x/12.92:((x+.055)/1.055)**2.4}).reduce((n,v,i)=>n+v*[.2126,.7152,.0722][i],0);
export function ratio(a:string,b:string){if(!validHex(a)||!validHex(b))return 0;const x=luminance(a),y=luminance(b);return (Math.max(x,y)+.05)/(Math.min(x,y)+.05)}
export function blend(a:string,b:string,p:number){return '#'+rgb(a).map((v,i)=>Math.round(v*(1-p)+rgb(b)[i]*p).toString(16).padStart(2,'0')).join('')}
export function checks(c:Palette){const result:{name:string;keys:ColorKey[];value:number}[]=[];for(const bg of ['bg','panel','bar','field','hover'] as const)for(const fg of ['text','muted','accent'] as const)result.push({name:fg+'/'+bg,keys:[fg,bg],value:ratio(c[fg],c[bg])});
 result.push({name:'선택 글자',keys:['text','select'],value:ratio(c.text,c.select)},{name:'선택 보조',keys:['muted','text','select'],value:ratio(blend(c.muted,c.text,.2),c.select)},{name:'선택 강조',keys:['accent','select'],value:ratio(c.accent,c.select)});
 for(const k of ['termtext','termPrompt','termDim','termBlue'] as const)result.push({name:k,keys:[k,'terminal'],value:ratio(c[k],c.terminal)});
 result.push({name:'터미널 선택',keys:['termtext','terminal','termPrompt'],value:ratio(c.termtext,blend(c.terminal,c.termPrompt,.25))});return result}
export function paletteOf(p:Prefs,systemLight:boolean){const t=p.mode==='custom'?p.themes.find(t=>t.id===p.activeId):undefined;const base=t?.base??(p.mode==='system'?(systemLight?'light':'dark'):p.mode==='light'?'light':'dark');return{base,colors:t?.colors??palettes[base]}}
export function paletteStyle(c:Palette):CSSProperties{return {...Object.fromEntries(fields.map(([k])=>['--'+k,c[k]])),'--selected-muted':blend(c.muted,c.text,.2),'--term-selected':blend(c.terminal,c.termPrompt,.25),colorScheme:ratio('#ffffff',c.bg)>4.5?'dark':'light'} as CSSProperties}
export function xtermPalette(c:Palette){return{background:c.terminal,foreground:c.termtext,cursor:c.termPrompt,selectionBackground:blend(c.terminal,c.termPrompt,.25),selectionForeground:c.termtext,green:c.termPrompt,brightGreen:c.termPrompt,blue:c.termBlue,brightBlue:c.termBlue,brightBlack:c.termDim}}
export function useAppearance(onError:(s:string)=>void){
 const [snapshot,setSnapshot]=useState<Snapshot>(initial),[ready,setReady]=useState(false),[systemLight,setSystemLight]=useState(()=>window.matchMedia('(prefers-color-scheme: light)').matches);
 const current=useRef(initial),loading=useRef(false),mounted=useRef(true),notify=useRef(onError);notify.current=onError;
 const accept=useCallback((data:Snapshot)=>{if(data.revision>=current.current.revision){current.current=data;if(mounted.current)setSnapshot(data)}},[]);
 const refresh=useCallback(async(revision?:number)=>{if(loading.current||revision!==undefined&&revision<=current.current.revision)return;loading.current=true;try{accept(await invoke<Snapshot>('appearance_get'));if(mounted.current)setReady(true)}catch(e){if(mounted.current)notify.current(errorText(e))}finally{loading.current=false;if(mounted.current)setReady(true)}},[accept]);
 useEffect(()=>{mounted.current=true;if('__TAURI_INTERNALS__' in window)void refresh();const mq=window.matchMedia('(prefers-color-scheme: light)');const changed=()=>setSystemLight(mq.matches);mq.addEventListener('change',changed);return()=>{mounted.current=false;mq.removeEventListener('change',changed)}},[refresh]);
 const apply=useCallback(async(prefs:Prefs,expectedRevision:number)=>{const data=await invoke<Snapshot>('appearance_apply',{req:{prefs,expectedRevision,confirmed:true}});accept(data);return data},[accept]);
 return{snapshot,ready,systemLight,refresh,apply,...paletteOf(snapshot.prefs,systemLight)}
}
