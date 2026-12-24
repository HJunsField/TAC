import {searchLines,type SearchOptions,type SearchResult} from './terminalSearchEngine';
const scope=self as unknown as {onmessage:((evt:MessageEvent<{lines:string[];options:SearchOptions}>)=>void)|null;postMessage:(result:SearchResult)=>void};
scope.onmessage=evt=>scope.postMessage(searchLines(evt.data.lines,evt.data.options));
