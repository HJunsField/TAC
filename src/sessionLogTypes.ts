export type LogSession={id:string;host:string;port:number;state:string;recording:boolean;historyBytes?:number;historySegments?:number};
export type LogSnapshot={sessionId:string;lines:string[];totalBytes:number;truncated:boolean;recording:boolean;state:string};
export const MAX_VIEW_LINES=500,MAX_VIEW_LINE_UNITS=1026,MAX_VIEW_TEXT_BYTES=65536;
/** Renderer never merges a stale/foreign result with the current selection. */
export function validSnapshot(data:LogSnapshot,selected:string):boolean{
    if(data.sessionId!==selected||!Array.isArray(data.lines)||data.lines.length>MAX_VIEW_LINES||!Number.isSafeInteger(data.totalBytes)||data.totalBytes<0)return false;
    let bytes=0;const enc=new TextEncoder();
    for(const line of data.lines){if(typeof line!=='string'||line.length>MAX_VIEW_LINE_UNITS)return false;bytes+=enc.encode(line).length;if(bytes>MAX_VIEW_TEXT_BYTES)return false}
    return typeof data.truncated==='boolean'&&typeof data.recording==='boolean'&&typeof data.state==='string';
}
export function labelState(state:string,recording:boolean){
    if(state==='active')return recording?'연결됨 · REC':'연결됨 · PAUSED';
    if(state==='closed')return '연결 종료';
    if(state==='failed')return '연결 실패';
    if(state==='approval')return '호스트 키 확인 대기';
    if(state==='connecting')return '연결 중';
    return '상태 확인 필요';
}
