"""Bounded graphics and process observations for this run's Chromium instance."""
from contextlib import contextmanager
import os
from pathlib import Path
import re
import select
import sys
import time


def backend(info):
    if not isinstance(info, dict) or not info.get('unmasked'):
        return 'unverified'
    renderer = info.get('renderer', '').lower()
    if re.search(r'swiftshader|llvmpipe|softpipe|swrast|lavapipe|software|\bwarp\b|basic render driver|gdi generic', renderer):
        return 'software'
    if re.search(r'virgl|virtualbox|virtual gpu|vmware|parallels|\bvenus\b', renderer):
        return 'unverified'
    if re.search(r'nvidia|geforce|quadro|radeon|\bamd\b|intel.*(?:graphics|arc)|apple (?:gpu|[am]\d)|adreno|mali|powervr|xclipse|vivante|videocore|tegra', renderer):
        return 'hardware'
    return 'unverified'


def oom_counts(path=None):
    # These are cgroup counters, shared by its processes; deltas cannot identify the killed task.
    try:
        if path is None:
            group = next(line[3:] for line in Path('/proc/self/cgroup').read_text().splitlines()
                         if line.startswith('0::/'))
            if '..' in Path(group).parts:
                return None
            path = Path('/sys/fs/cgroup')/group.lstrip('/')/'memory.events'
        with Path(path).open('rb') as stream:
            raw = stream.read(2049)
        if len(raw) > 2048:
            return None
        counts = {k:int(v) for k,v in re.findall(rb'(?m)^(oom|oom_kill|oom_group_kill) ([0-9]{1,18})$', raw)}
        return {k.decode():v for k,v in counts.items()} if b'oom' in counts and b'oom_kill' in counts else None
    except (StopIteration, OSError, ValueError, UnicodeError):
        return None


class BrowserLifecycle:
    def __init__(self, browser):
        self.data = {'page_crashes':0, 'disconnected_before_close':False, 'process_exited':None,
                     'exit_code':None, 'oom_cgroup_before':oom_counts(), 'oom_cgroup_after':None}
        self.closing = False
        self.handle = None
        browser.on('disconnected', lambda unused: self.disconnected())
        try:
            session = browser.new_browser_cdp_session()
            try:
                rows = session.send('SystemInfo.getProcessInfo')['processInfo']
                ids = [r['id'] for r in rows if r.get('type') == 'browser']
            finally:
                session.detach()
            if len(ids) != 1 or type(ids[0]) is not int or ids[0] <= 0:
                return
            # Bind to this running process, before attempting any product action.
            if os.name == 'nt':
                import ctypes
                from ctypes import wintypes as w
                api = ctypes.WinDLL('kernel32', use_last_error=True)
                for name, args, result in [
                    ('OpenProcess', [w.DWORD, w.BOOL, w.DWORD], w.HANDLE),
                    ('WaitForSingleObject', [w.HANDLE,w.DWORD], w.DWORD),
                    ('GetExitCodeProcess', [w.HANDLE,ctypes.POINTER(w.DWORD)], w.BOOL),
                    ('CloseHandle', [w.HANDLE], w.BOOL)]:
                    fn = getattr(api, name)
                    fn.argtypes, fn.restype = args, result
                self.handle = api.OpenProcess(0x100000 | 0x1000, False, ids[0])
                self.api = api
            elif hasattr(os, 'pidfd_open'):
                self.handle = os.pidfd_open(ids[0])
        except Exception:
            # A driver/platform may withhold process handles. Never substitute a guessed exit code.
            self.handle = None

    def disconnected(self):
        if not self.closing:
            self.data['disconnected_before_close'] = True

    def attach(self, page):
        def crashed(unused):
            self.data['page_crashes'] = min(32, self.data['page_crashes'] + 1)
        page.on('crash', crashed)

    def finish(self):
        self.data['oom_cgroup_after'] = oom_counts()
        if self.handle is None:
            return
        try:
            if os.name == 'nt':
                import ctypes
                from ctypes import wintypes as w
                result = self.api.WaitForSingleObject(self.handle, 1000)
                if result in (0, 258):
                    self.data['process_exited'] = result == 0
                code = w.DWORD()
                if result == 0 and self.api.GetExitCodeProcess(self.handle, ctypes.byref(code)):
                    self.data['exit_code'] = code.value
            else:
                self.data['process_exited'] = bool(select.select([self.handle], [], [], 1)[0])
        finally:
            if os.name == 'nt':
                self.api.CloseHandle(self.handle)
            else:
                os.close(self.handle)


def visibility_state(page, hidden, seconds=3):
    end = time.monotonic() + seconds
    while True:
        if page.evaluate('document.hidden') is hidden:
            return True
        if time.monotonic() >= end:
            return False
        page.wait_for_timeout(80)


@contextmanager
def background_window(context, page, mode):
    if mode == 'tab':
        cover = context.new_page()
        try:
            cover.bring_to_front()
            yield
        finally:
            cover.close()
            page.bring_to_front()
        return
    session = context.new_cdp_session(page)
    try:
        window = session.send('Browser.getWindowForTarget')
        window_id, previous = window['windowId'], window['bounds']['windowState']
        if previous not in ('normal','maximized','fullscreen'):
            raise ValueError('window is not initially visible')
        def change(state):
            session.send('Browser.setWindowBounds', {'windowId':window_id,'bounds':{'windowState':state}})
        try:
            change('minimized')
            yield
        finally:
            change('normal')
            if previous != 'normal':
                change(previous)
            page.bring_to_front()
    finally:
        session.detach()


def visibility_preflight(browser, mode, headless):
    result = {'mode':mode, 'trusted_hide':False, 'trusted_restore':False, 'available':False}
    if mode == 'native_window' and headless:
        return {**result, 'reason':'native_window_requires_headed_desktop'}
    with browser.new_context() as context:
        page = context.new_page()
        page.evaluate("""() => { window.releaseVisibility = []; document.addEventListener('visibilitychange',
          event => { if(event.isTrusted && releaseVisibility.length < 8) releaseVisibility.push(document.hidden); }); }""")
        try:
            with background_window(context, page, mode):
                result['trusted_hide'] = visibility_state(page, True) and page.evaluate(
                    'releaseVisibility.indexOf(true) >= 0')
            result['trusted_restore'] = visibility_state(page, False) and page.evaluate(
                'releaseVisibility.indexOf(true) >= 0 && releaseVisibility.indexOf(false, releaseVisibility.indexOf(true)+1) >= 0')
        except Exception:
            if not browser.is_connected() or page.is_closed():
                raise
        result['available'] = result['trusted_hide'] and result['trusted_restore']
        if not result['available']:
            result['reason'] = ('native_window_visibility_unavailable' if mode == 'native_window'
                                else 'browser_did_not_hide_background_tab')
    return result
