#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Render the published AVIF HDR benchmarks as a standalone HTML report."""
import argparse
import csv
import json
import math
from pathlib import Path

DOCS = Path(__file__).resolve().parents[2]/'docs'
DATA = {
    'public': {
        'L1': ('Seine · SDR', 400, 300), 'L2': ('Seine · 双倍增益图', 400, 300),
        'L3': ('Seine · ICC', 400, 300), 'L4': ('Seine · PQ', 400, 300),
        'L5': ('Seine · PQ 半尺寸增益图', 400, 300), 'C': ('Chromium', 200, 200),
        'K': ('金泽城', 1920, 1080), 'Y': ('blog.yuo.be', 1400, 933),
        'E06': ('Eric Chan · 06', 2400, 3000), 'E08': ('Eric Chan · 08', 3000, 1687),
    },
    'transparent': {
        'A1': ('颜色与透明度分块', 512, 600), 'A2': ('颜色与增益图分块不同', 512, 600),
        'A3': ('仅增益图分块', 128, 200), 'A4': ('写入版本扩展', 100, 100),
    },
    'grid': {
        'S': ('合成纹理', 512, 384), 'P': ('iPhone 15 Pro 裁切', 1536, 1152),
        'T': ('OpenHarmony 裁切', 1920, 1056),
    },
}
ORDER = [case for group in DATA.values() for case in group]
PARTS = ['dav1d', 'pixels', 'compose', 'other']


def require(cond, message):
    if not cond:
        raise ValueError(message)


def read(base, filename):
    path = base / filename
    with path.open(encoding='utf-8-sig', newline='') as f:
        for i, row in enumerate(csv.DictReader(f), 2):
            yield row, f'{path} line {i}'


def numbers(row, keys, where):
    values = {key: float(row[key]) for key in keys}
    require(all(math.isfinite(v) for v in values.values()), where+' nonfinite metric')
    return values


def load(base):
    perf, stages = {}, {}
    machines = {'x86_64': ('x86-64', 4), 'aarch64': ('ARM64', 2)}
    for row, loc in read(base, 'avif-hdr.csv'):
        require(row['arch'] in machines and row['group'] in DATA, loc+' unknown platform or group')
        name, cpus = machines[row['arch']]
        group = row['group']
        cases = DATA[group]
        c, n = row['case'], int(row['threads'])
        key = name, c, n
        require(row['op'] == 'decode' and c in cases and
                n in (1, cpus) and key not in perf, loc+' unexpected or duplicate run')
        m = numbers(row, ['A_ms', 'D_ms', 'A_mib', 'D_mib', 'speed', 'saving'], loc)
        require(min(m[k] for k in ('A_ms','D_ms','A_mib','D_mib')) > 0, loc+' invalid run')
        ratio = m['A_ms']/m['D_ms']
        saving = 1 - m['D_mib']/m['A_mib']
        speed_ok = ratio >= 2
        rss_ok = 10*m['D_mib'] <= 7*m['A_mib']
        require(math.isclose(ratio, m['speed']) and
                math.isclose(saving, m['saving'], abs_tol=1e-12) and
                row['time_pass'] == str(speed_ok) and row['memory_pass'] == str(rss_ok) and
                row['both'] == str(speed_ok and rss_ok), loc+' inconsistent verdict')
        title, w, h = cases[c]
        perf[key] = dict(arch=name, case=c, threads=n, group=group,
                         name=title, size=f'{w} × {h}', time=speed_ok, rss=rss_ok,
                         both=speed_ok and rss_ok, budget=m['A_ms']/2, **m)
    for row, loc in read(base, 'avif-hdr-stages.csv'):
        require(row['arch'] in machines, loc+' unknown platform')
        name, _ = machines[row['arch']]
        c = row['case']
        key = name, c, 1
        require(row['threads'] == '1' and key in perf and
                key not in stages and perf[key]['group'] != 'grid', loc+' invalid stage match')
        sample = perf[key]
        alpha = sample['group'] == 'transparent'
        _, w, h = DATA[sample['group']][c]
        require(row['layout'] == ('rgba' if alpha else 'rgb') and
                int(row['bytes']) == w*h*(8 if alpha else 6), loc+' wrong layout')
        values = numbers(row, [p+'_ms' for p in ['wall','cpu',*PARTS]], loc)
        require(min(values.values()) >= 0 and values['cpu_ms'] > 0 and
                values['wall_ms'] > 0 and values['dav1d_ms'] > 0 and
                math.isclose(sum(values[p+'_ms'] for p in PARTS), values['wall_ms']),
                loc+' inconsistent spans')
        for p in PARTS:
            pct = values[p+'_ms']*100/values['wall_ms']
            require(math.isclose(pct, float(row[p+'_pct']), abs_tol=1e-8), loc+' bad percentage')
            values[p+'_pct'] = pct
        require(int(row['rounds']) > 0 and int(row['pictures']) >= 2, loc+' incomplete profile')
        stages[key] = dict(**sample, **values, rounds=int(row['rounds']),
                           pictures=int(row['pictures']), delta=sample['budget']-values['dav1d_ms'])
    require(len(perf) == 68 and len(stages) == 28, f'missing runs ({len(perf)}/68, {len(stages)}/28)')
    def ordered(table):
        return sorted(table.values(), key=lambda r: (ORDER.index(r['case']), r['arch']=='ARM64', r['threads']))
    return {'perf': ordered(perf), 'stages': ordered(stages)}


PAGE = r'''<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>AVIF 解码与 HDR 合成 · libheif-rs</title>
<style>
:root{--ink:#172f39;--muted:#536b73;--rule:#d9e4e5;--green:#007868;--orange:#a14b12;--sky:#2f5fbb;--violet:#9167bc;--d:#3966ba;--p:#9267bd;--c:#008475;--o:#9eadba}
*{box-sizing:border-box}
body{margin:0;background:#f3f7f7;color:var(--ink);font:14px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI","Noto Sans CJK SC","Microsoft YaHei",sans-serif;font-variant-numeric:tabular-nums}
.wrap{width:min(1170px,94%);margin:auto}
header{background:#102f39;color:white}
.hero{display:flex;align-items:center;justify-content:space-between;padding:28px 0 18px;gap:25px}
.brand{font:600 13px/1.6 ui-monospace,monospace;letter-spacing:.12em;color:#87dfcf}
h1{font-size:clamp(24px,3.3vw,36px);line-height:1.22;letter-spacing:.015em;margin:9px 0}
p{margin:0}
.hero p{color:#d1e5e7}
.hero svg{width:190px;flex-shrink:0}
nav,.filters,.legend,.bar,.target{display:flex;align-items:center;gap:10px;flex-wrap:wrap}
nav{gap:32px}
button,select,input{font:inherit;padding:6px 10px;color:inherit;border-radius:7px;background:white;border:1px solid #bbccd0;min-height:38px}
button,select,summary{cursor:pointer}
button:hover,select:hover{border-color:var(--green);color:var(--green)}
:focus-visible{outline:3px solid #589bf8;outline-offset:2px}
nav button{background:transparent;color:#bdd3d7;border:none;border-radius:0;border-bottom:3px solid transparent;padding:10px 0;font-weight:600;font-size:15px}
nav button[aria-pressed=true],nav button:hover{color:white;border-color:#63decc}
[hidden]{display:none!important}
main{padding:20px 0 38px}
.stats,.panel,details{background:white;border:1px solid var(--rule);border-radius:12px}
.stats{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));padding:17px 0;margin-bottom:16px}
.stats div{border-right:1px solid var(--rule);padding:0 21px}
.stats div:last-child{border:none}
.stats span,.stats small{display:block;color:var(--muted);font-size:13px}
.stats strong{display:block;font:600 31px/1.35 Arial,sans-serif;margin:3px 0}
.stats strong i{font:400 17px/1.35 Arial,sans-serif;color:var(--muted)}
.stats small{font-size:12px}
.filters{padding:15px 17px 12px;gap:8px}
input{flex:1 1 140px;min-width:110px}
.hint{padding:0 17px 14px;color:var(--muted);font-size:13px}
.legend{padding:0 17px 14px;gap:8px 20px;font-size:13px}
.legend i,.part i{display:inline-block;vertical-align:middle;width:9px;height:9px;border-radius:2px;margin-right:5px}
.dav1d{background:var(--d)}.pixels{background:var(--p)}.compose{background:var(--c)}.other{background:var(--o)}
table{width:100%;border-collapse:separate;border-spacing:0;table-layout:fixed}
th,td{text-align:left;padding:13px 15px;overflow-wrap:anywhere}
th{border-block:1px solid var(--rule);font-size:13px;background:#edf4f4;color:#334f58;position:sticky;top:0;z-index:2}
td{border-bottom:1px solid #e5eded;vertical-align:middle}
tr:last-child td{border:none}
tr:hover td{background:#f7fafb}
td small{display:block;color:var(--muted);font-size:12px;margin-top:3px}
th:first-child{width:22%}th:nth-child(2){width:12%}
th:nth-child(3),th:nth-child(4){width:23%}
th:last-child{width:20%}
.diagnostic th:first-child{width:19%}.diagnostic th:nth-child(2){width:16%}
.diagnostic th:nth-child(3){width:31%}.diagnostic th:nth-child(4){width:19%}.diagnostic th:last-child{width:15%}
.code{display:inline-block;background:#e8effc;color:#27529c;border-radius:5px;padding:3px 6px;min-width:31px;margin-right:6px;text-align:center;font:bold 12px ui-monospace,monospace}
.mark{display:inline-block;border-radius:5px;padding:3px 8px;font-size:12px;font-weight:600}
.ok{color:var(--green)}.miss{color:var(--orange)}.mark.ok{background:#dbf5ed}.mark.miss{background:#fbead9}
.bar{gap:10px;flex-wrap:nowrap}
.track{background:#e1eaea;position:relative;height:7px;flex:1 1 70px;border-radius:2px}
.track:after{content:'';position:absolute;top:-4px;left:var(--target);width:2px;height:15px;background:#2b424a}
.track i{display:block;height:100%;background:#cd813e;border-radius:2px}
.ok .track i{background:#0a9884}
.bar b{font:600 15px Arial,sans-serif;min-width:59px;text-align:right}
.stack{display:flex;overflow:hidden;border-radius:3px;height:10px;width:100%;margin-bottom:7px}
.parts{display:grid;grid-template-columns:1fr 1fr;gap:3px 8px}
.part{font-size:12px;white-space:nowrap}
.part span{color:var(--muted);font-size:12px}
.empty{text-align:center;color:var(--muted);padding:30px}
details{padding:12px 18px;margin-top:15px;color:var(--muted);font-size:13px}
summary{font-weight:600;color:var(--ink)}
details p{margin-top:8px}
#top{position:fixed;right:10px;bottom:14px;z-index:5;background:#163f49;color:white;border:none;border-radius:7px;font-size:13px}
#top:hover{background:var(--green)}
@media(max-width:1040px){
 th,td{padding:11px 9px}.bar{gap:6px}.stats div{padding:0 14px}.parts{column-gap:4px}
}
@media(max-width:900px){
 .hero{padding:22px 0 10px}.hero svg{display:none}.hero p{font-size:13px}
 .stats{grid-template-columns:repeat(2,minmax(0,1fr));row-gap:13px;padding:14px 0}
 .stats div:nth-child(2){border:none}.stats strong{font-size:26px}
 .filters{display:grid;grid-template-columns:1fr 1fr;padding:12px;gap:7px}
 .filters>*{width:100%;min-width:0;font-size:13px;padding:5px 6px}
 input{grid-column:1/-1}.hint,.legend{padding:0 13px 12px;font-size:12px}
 table,tbody,td{display:block}
 thead{display:none}
 tr{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));align-items:start;gap:10px 16px;padding:13px 14px;border-top:1px solid var(--rule)}
 td{padding:0;border:none}
 td:before{content:attr(data-label);display:block;color:var(--muted);font-size:12px;margin-bottom:3px}
 td:first-child:before{display:none}
 table:not(.diagnostic) td:first-child{grid-row:1;grid-column:1/-1;padding-right:88px}
 table:not(.diagnostic) td:nth-child(2){grid-row:1;grid-column:2;text-align:right}
 table:not(.diagnostic) td:nth-child(2):before{display:none}
 td:last-child{grid-column:1/-1}
 td:last-child small{display:inline-block;margin-left:7px}
 .diagnostic td:first-child,.diagnostic td:nth-child(3){grid-column:1/-1}
 .diagnostic td:nth-child(2){grid-column:1;grid-row:2}
 .diagnostic td:nth-child(4){grid-column:2;grid-row:2}
 .diagnostic td:nth-child(3){grid-row:3}.diagnostic td:last-child{grid-row:4}
 .bar b{font-size:14px;min-width:46px}.part{font-size:13px}
 .stats small{font-size:11px}.stats span{font-size:12px}
}
@media(max-width:380px){
 .wrap{width:96%}.stats div{padding:0 9px}.hero{padding:16px 6px 8px}nav{gap:18px;padding:0 6px}
 tr{padding:12px 10px;gap:10px}td{font-size:13px}.code{min-width:28px}
 .hint,.legend,.part,.part span,td small{font-size:11px}
}
@media print{
 nav,.filters,#top,.hero svg{display:none}.wrap{width:100%}
 header,.hero p,.brand{background:white;color:black}
 tr{break-inside:avoid}th{position:static}.panel,.stats{border:none}
}
</style>
</head>
<body>
<header>
<div class="wrap">
<div class="hero">
<div>
<div class="brand">libheif-rs　/　ISO 21496-1</div>
<h1>AVIF 解码与 HDR 合成</h1>
<p>原版 libheif 1.23.7 搭配独立 C++ 合成，对比 Rust 实现。两边均使用 dav1d 1.5.1。</p>
</div>
<svg viewBox="0 0 190 100" aria-hidden="true" fill="none" stroke-width="2" stroke-linejoin="round">
<rect x="60" y="4" width="126" height="66" rx="6" stroke="#507380" fill="#204854"/>
<path d="M123 4V70M60 37H186" stroke="#507380"/>
<rect x="32" y="17" width="126" height="66" rx="6" stroke="#80a0a7" fill="#123845"/>
<path d="M95 17V83M32 50H158" stroke="#80a0a7"/>
<rect x="4" y="30" width="126" height="66" rx="6" stroke="#76d7c5" fill="#102f39"/>
<circle cx="96" cy="49" r="10" fill="#ffbe6d"/>
<path d="M10 87L46 46L83 90H12Z" fill="#176f69"/>
<path d="M50 90L82 61L124 87V90Z" fill="#55cab2"/>
</svg>
</div>
<nav aria-label="报告视图">
<button id="perf" aria-pressed="true">整体解码 · 68</button>
<button id="stages" aria-pressed="false">单核分段 · 28</button>
</nav>
</div>
</header>
<main class="wrap">
<noscript>请启用浏览器的 JavaScript 查看离线报告。</noscript>
<section class="stats" id="stats" aria-live="polite" aria-label="筛选结果汇总"></section>
<section class="panel" aria-label="测量数据">
<div class="filters">
<select id="arch" aria-label="平台"><option value="">全部平台</option><option>x86-64</option><option>ARM64</option></select>
<select id="group" aria-label="样本组"><option value="">全部样本</option><option value="public">公开 RGB</option><option value="transparent">透明 RGBA</option><option value="grid">Grid 重编码</option></select>
<select id="threads" aria-label="线程数"><option value="">全部线程</option><option value="one">单线程</option><option value="multi">并行</option></select>
<select id="verdict" aria-label="结果"></select>
<select id="order" aria-label="排序"></select>
<input id="query" type="search" placeholder="编号、样本名或尺寸" aria-label="搜索样本">
<button id="reset">重置筛选</button>
</div>
<p class="hint" id="hint"></p>
<div class="legend" id="legend" hidden>
<span><i class="dav1d"></i>dav1d 解码</span>
<span><i class="pixels"></i>颜色与平面转换</span>
<span><i class="compose"></i>HDR 合成与写入</span>
<span><i class="other"></i>其余</span>
</div>
<table id="table" aria-describedby="hint">
<thead><tr id="heads"></tr></thead>
<tbody id="body"></tbody>
</table>
<p class="empty" id="empty" hidden>当前筛选没有匹配项。请调整条件或重置筛选。</p>
</section>
<details open>
<summary>如何理解这些数据</summary>
<p><b>整体解码</b>　计时从内存里的 AVIF 到一档显示余量下的 BT.2020 线性 RGB16 或 RGBA16 成品。每端预热 2 次，再交替测 12 轮，取墙钟耗时中位数。峰值 RSS 取独立进程的 12 轮最大值，包含解码器、库、输入与输出。文件读写、校验和编码不计入解码耗时。</p>
<p><b>逐项验收</b>　加速倍数为原版耗时除以 Rust 耗时，目标至少 2×。峰值降幅为 1 减去 Rust 与原版的峰值之比，目标至少 30%。两项同时达标才算通过，判定使用未舍入数值。x86-64 并行为 4 线程，ARM64 并行为 2 线程。Grid 组使用重编码的 2 × 2 分块样本。并行使用相同的 CPU 预算。原版每个 dav1d 上下文为单线程，Rust 的独立 RGB10 增益图和大幅单块 HDR 底图还可在帧内并行。</p>
<p><b>单核分段</b>　对 10 份公开 RGB 和 4 份透明 RGBA 单独运行带计时的 Rust 解码。按总墙钟耗时选择 5 次测量的中位试次。各分段互斥，百分比均以这一轮的墙钟总时长为分母。CPU 时间单独列出，只表示进程消耗的总 CPU 时间。其余耗时包含容器解析、准备和计时开销。</p>
<p><b>2× 时间预算</b>　每项取对应平台原版单核耗时的一半，与诊断中的 dav1d 时间比较。若 dav1d 一项已用尽预算，保持该耗时不变时，仅优化余下步骤很难达到 2×。有余量时，剩余步骤仍需全部装入该时间。诊断与验收分开运行，受调度、频率和计时开销影响，接近边界的结果需复测。这个估算不参与验收，也不能推断并行性能。</p>
</details>
</main>
<button id="top" hidden>回到顶部 ↑</button>
<script>
'use strict';
const data = @@DATA@@;
const $ = id => document.getElementById(id);
const parts = ['dav1d','pixels','compose','other'];
const labels = ['dav1d 解码','颜色与平面转换','HDR 合成与写入','其余'];
const groupNames = {public:'公开 RGB', transparent:'透明 RGBA', grid:'Grid 重编码'};
const fields = {
 perf:['样本与尺寸','平台与线程','加速倍数 · 耗时 ms','峰值降幅 · RSS MiB','验收与时间预算'],
 stages:['样本与平台','单核耗时 ms','分段耗时 ms · 墙钟占比','dav1d 与 2× 预算','实测加速倍数']
};
const tests = {
 perf:{all:'全部结果', both:'双项达标', incomplete:'未全部达标', slow:'耗时未达标', high:'内存未达标', regress:'慢于原版'},
 stages:{all:'全部诊断', over:'dav1d 超出预算', room:'dav1d 未超预算', slow:'实测未达 2×', first:'合成耗时最长'}
};
const sorts = {
 perf:{normal:'样本顺序',speed:'加速由低到高',saving:'降幅由低到高',D_ms:'Rust 耗时最长',D_mib:'Rust 峰值最高'},
 stages:{normal:'样本顺序',delta:'预算余量最少',dav1d_pct:'解码占比最高',compose_pct:'合成占比最高',compose_ms:'合成耗时最长'}
};
let view='perf';
const speedMax=Math.max(2.5,...data.perf.map(r=>r.speed));
const memoryMax=Math.max(.45,...data.perf.map(r=>r.saving));
const num=(n,d=2)=>n.toFixed(d);
const value=n=>n>0&&n<.001?'＜0.001':num(n,3);
function heading(label,shown,caption,cls=''){
 return `<div><span>${label}</span><strong class="${cls}">${shown}</strong><small>${caption}</small></div>`;
}
function cards(rows){
 const count=f=>rows.filter(f).length;
 const rate=f=>`${count(f)} <i>/ ${rows.length}</i>`;
 const selected=heading('当前筛选',`${rows.length} <i>/ ${data[view].length}</i>`,`${new Set(rows.map(r=>r.case)).size} 份样本`);
 if(view==='perf')return selected+
   heading('双项达标',rate(r=>r.both),'同一条目同时满足两项','ok')+
   heading('耗时达标',rate(r=>r.time),'加速至少 2×')+
   heading('内存达标',rate(r=>r.rss),'峰值 RSS 下降至少 30%');
 return selected+
    heading('dav1d 超出预算',rate(r=>r.delta<0),'解码耗时超过原版的一半','miss')+
    heading('合成耗时最长',rate(first),'含插值、合成与写入')+
    heading('实测达到 2×',rate(r=>r.time),'来自单核整体验收','ok');
}
function badge(text,pass){
 return `<span class="mark ${pass?'ok':'miss'}">${text}</span>`;
}
function meter(v,limit,goal,label,pass){
 return `<div class="bar ${pass?'ok':'miss'}"><div class="track" style="--target:${100*goal/limit}%" aria-hidden="true"><i style="width:${100*Math.max(0,v)/limit}%"></i></div><b>${label}</b></div>`;
}
function caseCell(r,extra){
 return `<b><span class="code">${r.case}</span>${r.name}</b><small>${extra} · ${r.size}</small>`;
}
function speed(r){
 return num(r.speed,Math.abs(r.speed-2)<.005?4:2)+'×';
}
function perfCells(r){
 const text=r.both?'双项达标':r.time?'仅耗时达标':r.rss?'仅内存达标':'两项未达标';
 const pct=num(100*r.saving,Math.abs(r.saving-.3)<.0005?3:1)+'%';
 const gap=r.D_ms-r.budget;
 return [caseCell(r,groupNames[r.group]),
  `<b>${r.arch}</b><small>${r.threads} 线程</small>`,
  meter(r.speed,speedMax,2,speed(r),r.time)+`<small>${num(r.A_ms)} → ${num(r.D_ms)}</small>`,
  meter(r.saving,memoryMax,.30,pct,r.rss)+`<small>${num(r.A_mib)} → ${num(r.D_mib)}</small>`,
  badge(text,r.both)+`<small>预算 ${num(r.budget)} ms · ${gap>0?'超':'余'} ${num(Math.abs(gap))} ms</small>`];
}
function stageCells(r){
 const bands=parts.map((p,i)=>`<i class="${p}" style="width:${r[p+'_pct']}%"></i>`).join('');
 const detail=parts.map((p,i)=>`<div class="part" title="${labels[i]}"><i class="${p}"></i>${value(r[p+'_ms'])} <span>${num(r[p+'_pct'],1)}%</span></div>`).join('');
 const budget=r.delta<0?'超出':'剩余';
 return [caseCell(r,r.arch),
  `<b>墙钟 ${value(r.wall_ms)}</b><small>CPU ${value(r.cpu_ms)}</small><small>${r.rounds} 轮 · ${r.pictures} 帧</small>`,
  `<div class="stack" aria-hidden="true">${bands}</div><div class="parts">${detail}</div>`,
  badge(`${budget} ${value(Math.abs(r.delta))} ms`,r.delta>=0)+
   `<small>dav1d ${value(r.dav1d_ms)} ms</small><small>预算 ${value(r.budget)} ms</small>`,
  `<b class="${r.time?'ok':'miss'}">${speed(r)}</b><small>原版 ${num(r.A_ms)} ms</small><small>Rust ${num(r.D_ms)} ms</small>`];
}
function first(r){
 return r.compose_ms>Math.max(r.dav1d_ms,r.pixels_ms,r.other_ms);
}
function render(){
 const arch=$('arch').value, group=$('group').value, threads=$('threads').value;
 const criterion=$('verdict').value, order=$('order').value;
 const norm=s=>s.toLowerCase().replace(/\s/g,'').replace(/×/g,'x');
 const query=norm($('query').value);
 const test={all:()=>true,both:r=>r.both,incomplete:r=>!r.both,slow:r=>!r.time,high:r=>!r.rss,
             regress:r=>r.speed<1,over:r=>r.delta<0,room:r=>r.delta>=0,first}[criterion];
 const rows=data[view].filter(r=>(!arch||r.arch===arch)&&(!group||r.group===group)
    &&(view==='stages'||!threads||(r.threads===1)===(threads==='one'))
    &&test(r)&&(!query||norm(r.case+' '+r.name+' '+r.size).includes(query)));
 if(order!=='normal'){
  const factor=['speed','saving','delta'].includes(order)?1:-1;
  rows.sort((a,b)=>factor*(a[order]-b[order]));
 }
 $('stats').innerHTML=cards(rows);
 $('empty').hidden=rows.length>0;
 $('table').hidden=rows.length===0;
 $('body').innerHTML=rows.map(r=>{
  const cells=view==='perf'?perfCells(r):stageCells(r);
  return '<tr>'+cells.map((v,i)=>`<td data-label="${fields[view][i]}">${v}</td>`).join('')+'</tr>';
 }).join('');
}
function options(obj){return Object.entries(obj).map(([v,k])=>`<option value="${v}">${k}</option>`).join('')}
function change(next){
 view=next;
 const stage=view==='stages';
 $('threads').hidden=stage;
 $('threads').value='';
 $('group').querySelector('[value=grid]').hidden=stage;
 if(stage&&$('group').value==='grid')$('group').value='';
 $('perf').setAttribute('aria-pressed',!stage);
 $('stages').setAttribute('aria-pressed',stage);
 $('verdict').innerHTML=options(tests[view]);
 $('order').innerHTML=options(sorts[view]);
 $('heads').innerHTML=fields[view].map(t=>'<th scope="col">'+t+'</th>').join('');
 $('hint').textContent=stage
   ?'单线程独立诊断。百分比按墙钟耗时计算，CPU 总时间单列。2× 预算取原版单核耗时的一半，余量仅供定位瓶颈。'
   :'数值按原版 → Rust 排列。竖线标示 2× 加速和 30% 峰值降幅目标，时间预算为对应原版耗时的一半。';
 $('legend').hidden=!stage;
 $('table').classList.toggle('diagnostic',stage);
 render();
}
for(const id of ['arch','threads','verdict','group','order'])$(id).addEventListener('change',render);
$('query').addEventListener('input',render);
$('reset').onclick=()=>{for(const k of ['arch','query','group'])$(k).value='';change(view)};
$('stages').onclick=()=>change('stages');
$('perf').onclick=()=>change('perf');
$('top').onclick=()=>window.scrollTo(0,0);
window.addEventListener('scroll',()=>{$('top').hidden=window.scrollY<400},{passive:true});
change('perf');
</script>
</body>
</html>'''


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--input', type=Path, default=DOCS, help='directory containing both HDR CSVs')
    ap.add_argument('--output', type=Path, required=True, help='destination HTML file')
    args = ap.parse_args()
    base, output = args.input, args.output
    payload = json.dumps(load(base), ensure_ascii=False, separators=(',', ':'), allow_nan=False)
    page = PAGE.replace('@@DATA@@', payload.replace('<', r'\u003c'))
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(page, encoding='utf-8')
    print(output)


if __name__ == '__main__':
    main()
