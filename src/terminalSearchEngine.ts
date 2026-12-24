// Pure bounded search over a snapshot of logical xterm lines, no remote IPC.
export type SearchOptions={query:string;regex:boolean;matchCase:boolean;direction:'next'|'previous';anchor:{group:number;offset:number};strict:boolean};
export type Hit={group:number;start:number;end:number;index:number};
export type SearchResult={hit:Hit|null;total:number;error?:string};
export const MAX_QUERY=256;
export function searchLines(lines:readonly string[],opts:SearchOptions):SearchResult{
    if(!opts.query)return {hit:null,total:0};
    if(opts.query.length>MAX_QUERY)return {hit:null,total:0,error:'검색어는 256자 이하로 입력하세요.'};
    let pattern:RegExp;
    try{
        const source=opts.regex?opts.query:opts.query.replace(/[.*+?^${}()|[\]\\]/g,'\\$&');
        pattern=new RegExp(source,opts.matchCase?'gu':'giu');
    }catch{return {hit:null,total:0,error:'유효하지 않은 정규식입니다.'}}
    let first:Hit|null=null,last:Hit|null=null,target:Hit|null=null,total=0;
    for(let group=0;group<lines.length;group++){
        const line=lines[group];pattern.lastIndex=0;let match:RegExpExecArray|null;
        while((match=pattern.exec(line))!==null){
            // Zero-width assertions cannot be represented by an xterm selection.
            if(match[0].length===0){
                if(pattern.lastIndex>=line.length)break;
                const cp=line.codePointAt(pattern.lastIndex);pattern.lastIndex+=cp!==undefined&&cp>0xffff?2:1;continue;
            }
            const hit={group,start:match.index,end:match.index+match[0].length,index:++total};
            first??=hit;last=hit;
            const order=group-opts.anchor.group||hit.start-opts.anchor.offset;
            if(opts.direction==='next'&&(opts.strict?order>0:order>=0))target??=hit;
            if(opts.direction==='previous'&&(opts.strict?order<0:order<=0))target=hit;
        }
    }
    return {hit:target??(opts.direction==='next'?first:last),total};
}
