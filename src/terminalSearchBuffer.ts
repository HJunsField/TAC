import type {Terminal} from '@xterm/xterm';
import type {Hit,SearchOptions} from './terminalSearchEngine';
const MAX_CELLS=400_000,MAX_TEXT_UNITS=800_000;
type LogicalLine={text:string;starts:number[];ends:number[];row:number};
export type Snapshot={lines:LogicalLine[];cols:number;limited:boolean;type:string};
export function snapshotTerminal(term:Terminal):Snapshot{
    const buffer=term.buffer.active,cols=term.cols;
    const earliest=Math.max(0,buffer.length-Math.floor(MAX_CELLS/Math.max(cols,1)));
    const lines:LogicalLine[]=[];let units=0,limited=earliest>0;
    for(let y=earliest;y<buffer.length;y++){
        const line=buffer.getLine(y);if(!line)continue;
        let group=lines.at(-1);
        if(!group||!line.isWrapped){group={text:'',starts:[],ends:[],row:y};lines.push(group)}
        const wrappedNext=Boolean(buffer.getLine(y+1)?.isWrapped);
        // Hard-line trailing grid padding is not output. Wrapped rows retain
        // intervening spaces; wide glyph continuation cells are skipped.
        let displayEnd=cols;
        if(!wrappedNext){
            displayEnd=0;
            for(let x=cols-1;x>=0;x--){
                const cell=line.getCell(x);
                if(cell&&cell.getWidth()>0&&cell.getChars()){displayEnd=Math.min(cols,x+Math.max(1,cell.getWidth()));break}
            }
        }
        for(let x=0;x<displayEnd;x++){
            const cell=line.getCell(x);if(!cell||cell.getWidth()===0)continue;
            const chars=cell.getChars()||' ',width=Math.max(1,cell.getWidth());
            if(units+chars.length>MAX_TEXT_UNITS){limited=true;return {lines,cols,limited,type:buffer.type}}
            group.text+=chars;units+=chars.length;
            for(let j=0;j<chars.length;j++){group.starts.push(y*cols+x);group.ends.push(y*cols+x+width)}
        }
    }
    return {lines,cols,limited,type:buffer.type};
}
export function offsetAnchor(snapshot:Snapshot,cell:number):SearchOptions['anchor']{
    for(let group=0;group<snapshot.lines.length;group++){
        const starts=snapshot.lines[group].starts;
        if(!starts.length||starts[starts.length-1]<cell)continue;
        const offset=starts.findIndex(start=>start>=cell);
        if(offset>=0)return {group,offset};
    }
    return {group:snapshot.lines.length,offset:0};
}
export function hitCells(snapshot:Snapshot,hit:Hit):{start:number;end:number;text:string}|null{
    const line=snapshot.lines[hit.group];if(!line||hit.start<0||hit.end<=hit.start||hit.end>line.text.length)return null;
    const start=line.starts[hit.start],end=line.ends[hit.end-1];
    return Number.isFinite(start)&&Number.isFinite(end)&&end>start?{start,end,text:line.text.slice(hit.start,hit.end)}:null;
}
