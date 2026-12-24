export const OPEN_TERMINAL_SEARCH='tac-terminal-search-open';
/** Route a click only to the selected session's own terminal host. */
export function openTerminalSearch(sessionId:string){
    const pane=Array.from(document.querySelectorAll<HTMLElement>('[data-session-id]')).find(el=>el.dataset.sessionId===sessionId&&el.querySelector('.terminal-host'));
    pane?.querySelector('.terminal-host')?.dispatchEvent(new Event(OPEN_TERMINAL_SEARCH));
}
