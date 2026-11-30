"""Publish bounded code locations and declared test symbols, never assertion values."""
import os
from pathlib import Path
import re
import io
import json


SYMBOL = re.compile(r"[A-Za-z_][A-Za-z_0-9]*(?:::[A-Za-z_][A-Za-z_0-9]*){0,24}\Z")
LOCATION = re.compile(r"(?<![\w/])((?:[A-Za-z]:)?[/A-Za-z_0-9.-]+\.(?:rs|mjs|js|py)):(\d{1,6}):(\d{1,6})")


def test_symbols(names):
    accepted = sorted(name for name in names if isinstance(name, str) and len(name) <= 320 and SYMBOL.fullmatch(name))
    return {"failed_tests": accepted[:64], "unpublished_failure_names": len(names)-min(len(accepted), 64)}


def code_locations(text, root, cwd, known_sources):
    root, cwd = Path(root).absolute(), Path(cwd).absolute()
    known = set(known_sources)
    records = []
    # Node file URLs and Windows stack separators refer to code, not a URL to visit.
    normalized = text.replace("\\", "/").replace("file://", "")
    for name, line, column in LOCATION.findall(normalized):
        if name.startswith("/") and re.match("[A-Za-z]:/", name[1:]):
            name = name[1:]
        path = Path(name)
        choices = [path] if path.is_absolute() else [cwd/path, root/path]
        for candidate in choices:
            candidate = Path(os.path.normpath(candidate))
            if not candidate.is_relative_to(root):
                continue
            relative = candidate.relative_to(root).as_posix()
            if relative not in known or not int(line) or not int(column):
                continue
            row = {"file": relative, "line": int(line), "column": int(column)}
            if row not in records:
                records.append(row)
            break
        if len(records) == 16:
            break
    return records


def checked_locations(rows, known_sources):
    known = set(known_sources)
    if not isinstance(rows, list) or len(rows) > 16:
        raise ValueError('Invalid bounded code-location report')
    for row in rows:
        if (not isinstance(row, dict) or set(row) != {'file', 'line', 'column'} or row['file'] not in known
                or any(type(row[key]) is not int or not 0 < row[key] < 1000000 for key in ('line', 'column'))):
            raise ValueError('Code-location report includes unregistered data')
    return rows


def harness_result(group):
    counts = group["counts"]
    return {"source": group["source"], "artifact_sha256": group["sha256"],
            "counts": {key: counts[key] for key in ("passed", "failed", "ignored", "filtered")},
            **test_symbols(counts["failed_tests"]), "failure_locations": group.get("failure_locations", [])}


COMPILER_LOG_LIMIT = 16 * 1024 * 1024
COMPILER_LINE_LIMIT = 64 * 1024
MS_ERROR = re.compile(r'(?:\b(?:fatal\s+)?error\s+|(?:致命)?错误\s*)((?:LNK|MSB|FTK|TRK|MIDL|RC|C|D|U)[0-9]{4})(?=\s*[:：]|$)', re.I | re.ASCII)
RUST_ERROR = re.compile(r'^\s*(?:error|fatal error)\[(E[0-9]{4})\]\s*:', re.ASCII)
RUST_LOCATION = re.compile(r'^\s*(?:-->|:::)\s+(.+?):([1-9][0-9]{0,5}):([1-9][0-9]{0,5})\s*$')
MS_LOCATION = re.compile(r'^(?:\s*[0-9]+>)?\s*(.+?)\(([1-9][0-9]{0,5})(?:,([1-9][0-9]{0,5}))?\)\s*:\s*$', re.I)
CMAKE_LOCATION = re.compile(r'^\s*CMake Error at (.+?):([1-9][0-9]{0,5})(?:\s*\(|:|$)', re.I)
TEXT_ERROR_LOCATION = re.compile(r'^\s*(.+?):([1-9][0-9]{0,5}):([1-9][0-9]{0,5}):\s*(?:fatal )?error\s*:', re.I)
CODE_TOOL = {'LNK':'link', 'MSB':'msbuild', 'FTK':'file_tracker', 'TRK':'file_tracker',
             'C':'msvc', 'D':'msvc_driver', 'RC':'resource_compiler', 'MIDL':'midl', 'U':'nmake'}
CODE_SUFFIXES = {'.rs','.c','.cc','.cpp','.cxx','.h','.hh','.hpp','.hxx','.inl','.cmake','.toml','.ps1',
                 '.targets','.props','.rc','.s','.asm','.js','.mjs','.py','.sh'}
COMPILER_CLASS = {
    'missing_file':r'no such file or directory|cannot find the (?:file|path) specified|cannot open include file|file not found|os error [23]\b|找不到指定的(?:文件|路径)',
    'file_open_failed':r'cannot open (?:input |source )?file|could not open file',
    'permission_denied':r'permission denied|access is denied|access denied|os error (?:5|13)\b|拒绝访问',
    'path_too_long':r'path too long|file ?name (?:is |or extension is )?too long|os error 206\b|文件名或扩展名太长',
    'disk_full':r'no space left on device|not enough space on the disk|disk (?:is )?full|os error (?:28|112)\b|磁盘空间不足',
    'out_of_memory':r'out of (?:heap |virtual )?memory|cannot allocate memory|insufficient memory|not enough memory resources|内存不足',
    'linker_error':r'linking with .{1,160} failed|linker command failed|undefined reference to|unresolved external symbol',
    'custom_build_failure':r'failed to run custom build command|custom build command .{1,100} failed',
    'cargo_compile_failure':r'could not compile\b',
    'compiler_crash':r'internal compiler error|the compiler unexpectedly panicked',
    'signal_kill':r'\bSIGKILL\b|\bsignal: 9\b',
    'invalid_encoding':r'invalid (?:utf-?8|unicode)|not valid utf-?8|invalid byte sequence',
    'toolchain_missing':r'could not find any instance of visual studio|build tools for .{1,120} cannot be found|no .{0,20}compiler could be found',
}
COMPILER_CLASS = {name:re.compile(pattern,re.I|re.ASCII) for name,pattern in COMPILER_CLASS.items()}
ERROR_HEADER = re.compile(r'^\s*(?:(?:fatal )?error\s*:|CMake Error\b|ninja:\s*(?:error|build stopped)\b|'
                          r'(?:ld(?:\.lld)?|lld-link|clang(?:\+\+)?|gcc|cc|collect2)(?:\.exe)?:\s*(?:fatal )?error\b)|'
                          r':\s*(?:fatal )?error\s*:|\b(?:signal: 9, SIGKILL|internal compiler error):?', re.I|re.ASCII)


def compiler_failure(text, root, cwd, known_sources):
    """Project private build stderr to fixed codes, textual classes and registered source locations.

    Line numbers refer to the private combined log. Repeated diagnostic signatures retain their
    first line and up to four source locations. A textual class records the reported symptom.
    """
    if not isinstance(text, (str, bytes)) or len(text) > COMPILER_LOG_LIMIT:
        raise ValueError('compiler diagnostic input exceeds the 16 MiB bound or has an unsupported type')
    raw = text.encode('utf-8', errors='replace') if isinstance(text,str) else text
    if len(raw) > COMPILER_LOG_LIMIT:
        raise ValueError('compiler diagnostic input exceeds the 16 MiB bound')
    root, cwd, known = Path(root).absolute(), Path(cwd).absolute(), set(known_sources)
    out = {'schema_version':1, 'diagnostics':[], 'diagnostic_lines':0, 'unclassified_lines':0, 'omitted_lines':0, 'oversized_lines':0}
    rows = {}

    def source_location(row, name, line, column):
        if row is None or len(row['locations']) >= 4 or not isinstance(name,str) or len(name)>1024:
            return
        if type(line) is not int or not 0<line<1000000 or (column is not None and (type(column) is not int or not 0<column<1000000)):
            return
        if not name.isprintable():
            return
        path = Path(name.replace('\\','/'))
        if path.suffix.lower() not in CODE_SUFFIXES and path.name!='CMakeLists.txt':
            return
        for proposed in ([path] if path.is_absolute() else [cwd/path, root/path]):
            path_value = Path(os.path.normpath(proposed))
            if not path_value.is_relative_to(root):
                continue
            rel = path_value.relative_to(root).as_posix()
            if rel not in known:
                continue
            item = {'file':rel, 'line':line, 'column':column}
            if item not in row['locations']:
                row['locations'].append(item)
            return

    def record(number, tool, code, message, classes=None):
        if classes is None:
            classes = [name for name,pattern in COMPILER_CLASS.items() if pattern.search(message)]
        if tool=='cmake':
            classes.append('cmake_error')
        if tool=='link' and 'linker_error' not in classes:
            classes.append('linker_error')
        key = (tool,code,tuple(classes))
        out['diagnostic_lines'] += 1
        if not code and not classes:
            out['unclassified_lines'] += 1
        if key in rows or len(rows)>=32:
            out['omitted_lines'] += 1
            return rows.get(key)
        row = {'log_line':number, 'tool':tool, 'code':code, 'classes':classes, 'locations':[]}
        rows[key] = row
        out['diagnostics'].append(row)
        return row

    last, last_number, cause_through = None, 0, 0
    for number, line_bytes in enumerate(io.BytesIO(raw),1):
        if len(line_bytes)>COMPILER_LINE_LIMIT:
            out['oversized_lines'] += 1
            last = None
            continue
        if len(line_bytes)<5:
            continue
        line = line_bytes.decode('utf-8',errors='replace').strip('\r\n')
        if '\x1b' in line:
            line = re.sub(r'\x1b\[[0-9;]{0,40}m','',line)
        head = line.lstrip()
        if head=='Caused by:' and last_number and number-last_number<=8:
            cause_through = number+5
            continue
        if head.startswith('{'):
            # Artifact records and diagnostic explanation/rendered/source text can contain arbitrary data.
            if '"compiler-message"' not in line and '"$message_type"' not in line:
                continue
            try:
                data = json.loads(head)
            except (ValueError,RecursionError):
                continue
            if not isinstance(data,dict):
                continue
            msg = data.get('message') if data.get('reason')=='compiler-message' else data if data.get('$message_type')=='diagnostic' else None
            if not isinstance(msg,dict) or msg.get('level')!='error':
                continue
            code = msg.get('code')
            code = code.get('code') if isinstance(code,dict) else None
            code = code if isinstance(code,str) and re.fullmatch(r'E[0-9]{4}',code) else None
            message = msg.get('message')
            row = record(number,'rustc',code,message if isinstance(message,str) else '')
            spans = msg.get('spans')
            for span in spans[:64] if isinstance(spans,list) else ():
                if isinstance(span,dict) and span.get('is_primary') is True:
                    source_location(row,span.get('file_name'),span.get('line_start'),span.get('column_start'))
            last = None
            continue
        location = RUST_LOCATION.match(line) if head.startswith(('-->',':::')) else None
        if location:
            if last is not None and number-last_number<=3:
                source_location(last,location[1],int(location[2]),int(location[3]))
            continue
        rust = RUST_ERROR.match(line)
        ms = MS_ERROR.search(line) if not rust and ('error' in line.lower() or '错误' in line) else None
        if ms:
            prefix = line[:ms.start()].rstrip()
            if prefix and not prefix.endswith((':','：')):
                ms = None
        if not (rust or ms or ERROR_HEADER.search(line)):
            if number<=cause_through and head!=line:
                facts = [name for name,pattern in COMPILER_CLASS.items() if pattern.search(head)]
                if facts:
                    record(number,'compiler_or_driver',None,'',facts)
            continue
        code = rust[1] if rust else ms[1].upper() if ms else None
        if ms:
            tool = CODE_TOOL[code[:-4]]
        elif rust:
            tool = 'rustc'
        elif head.lower().startswith('cmake error'):
            tool = 'cmake'
            cause_through = number+5
        elif head.lower().startswith('ninja:'):
            tool = 'ninja'
        else:
            tool = 'compiler_or_driver'
        last, last_number = record(number,tool,code,line), number
        if ms:
            match = MS_LOCATION.match(line[:ms.start()])
            if match:
                source_location(last,match[1].strip(),int(match[2]),int(match[3]) if match[3] else None)
        elif tool=='cmake':
            match = CMAKE_LOCATION.match(line)
            if match:
                source_location(last,match[1],int(match[2]),None)
        elif not rust:
            match = TEXT_ERROR_LOCATION.match(line)
            if match:
                source_location(last,match[1],int(match[2]),int(match[3]))
    return out
