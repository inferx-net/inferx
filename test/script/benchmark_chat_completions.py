#!/usr/bin/env python3
import argparse
import http.client
import json
import os
import statistics
import sys
import time
from dataclasses import dataclass
from typing import Dict, Iterable, List, Optional, Tuple
from urllib.parse import urlparse


DEFAULT_ENDPOINT = (
    "https://model.inferx.net/endpoints/v1/chat/completions"
)


@dataclass
class RunResult:
    model: str
    ok: bool
    status: Optional[int]
    ttft_s: Optional[float]
    total_s: Optional[float]
    output_tokens: int
    tps: Optional[float]
    chunk_count: int = 0
    page_tps: Optional[float] = None
    error: Optional[str] = None


def percentile(values: List[float], pct: float) -> float:
    if not values:
        return 0.0
    if len(values) == 1:
        return values[0]
    sorted_values = sorted(values)
    rank = (len(sorted_values) - 1) * pct
    lower = int(rank)
    upper = min(lower + 1, len(sorted_values) - 1)
    weight = rank - lower
    return sorted_values[lower] * (1 - weight) + sorted_values[upper] * weight


def iter_sse_events(resp: http.client.HTTPResponse) -> Iterable[str]:
    data_lines: List[str] = []
    while True:
        raw = resp.readline()
        if raw == b"":
            if data_lines:
                yield "\n".join(data_lines)
            return

        line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
        if line == "":
            if data_lines:
                yield "\n".join(data_lines)
                data_lines = []
            continue
        if line.startswith(":"):
            continue
        if line.startswith("data:"):
            data_lines.append(line[5:].lstrip())


def extract_delta_text(event: Dict) -> str:
    choices = event.get("choices") or []
    if not choices:
        return ""
    delta = choices[0].get("delta") or {}
    text_parts: List[str] = []
    for key in ("content", "reasoning_content", "reasoning", "text"):
        value = delta.get(key)
        if isinstance(value, str):
            text_parts.append(value)
    choice_text = choices[0].get("text")
    if isinstance(choice_text, str):
        text_parts.append(choice_text)
    return "".join(text_parts)


def extract_completion_tokens(event: Dict) -> Optional[int]:
    usage = event.get("usage")
    if not isinstance(usage, dict):
        return None
    completion_tokens = usage.get("completion_tokens")
    if isinstance(completion_tokens, int):
        return completion_tokens
    return None


def open_connection(endpoint: str, timeout: float) -> Tuple[http.client.HTTPConnection, str, str]:
    parsed = urlparse(endpoint)
    if parsed.scheme not in ("http", "https"):
        raise ValueError(f"unsupported endpoint scheme: {parsed.scheme}")

    path = parsed.path or "/"
    if parsed.query:
        path = f"{path}?{parsed.query}"

    if parsed.scheme == "https":
        conn = http.client.HTTPSConnection(parsed.netloc, timeout=timeout)
    else:
        conn = http.client.HTTPConnection(parsed.netloc, timeout=timeout)
    return conn, parsed.netloc, path


def run_once(args: argparse.Namespace, model: str) -> RunResult:
    payload = {
        "model": model,
        "messages": [{"role": "user", "content": args.prompt}],
        "stream": True,
    }
    if args.max_tokens is not None:
        payload["max_tokens"] = args.max_tokens
    if args.temperature is not None:
        payload["temperature"] = args.temperature
    if args.include_usage:
        payload["stream_options"] = {"include_usage": True}

    body = json.dumps(payload).encode("utf-8")
    headers = {
        "Content-Type": "application/json",
        "Content-Length": str(len(body)),
    }
    if args.api_key:
        headers["Authorization"] = f"Bearer {args.api_key}"

    conn: Optional[http.client.HTTPConnection] = None
    started_at = time.perf_counter()
    first_token_at: Optional[float] = None
    last_token_at: Optional[float] = None
    completion_tokens: Optional[int] = None
    approx_tokens = 0
    chunk_count = 0

    try:
        conn, _host, path = open_connection(args.endpoint, args.timeout)
        conn.request("POST", path, body=body, headers=headers)
        resp = conn.getresponse()

        if resp.status >= 400:
            error_body = resp.read().decode("utf-8", errors="replace")
            return RunResult(
                model=model,
                ok=False,
                status=resp.status,
                ttft_s=None,
                total_s=time.perf_counter() - started_at,
                output_tokens=0,
                tps=None,
                error=error_body[:500],
            )

        for data in iter_sse_events(resp):
            if data == "[DONE]":
                break

            try:
                event = json.loads(data)
            except json.JSONDecodeError:
                continue

            token_count = extract_completion_tokens(event)
            if token_count is not None:
                completion_tokens = token_count

            delta_text = extract_delta_text(event)
            if delta_text:
                now = time.perf_counter()
                if first_token_at is None:
                    first_token_at = now
                last_token_at = now
                chunk_count += 1
                # Fallback only. Prefer API-reported completion_tokens when present.
                approx_tokens += max(1, len(delta_text.split()))

        finished_at = time.perf_counter()
        output_tokens = completion_tokens if completion_tokens is not None else approx_tokens
        decode_s = None
        if first_token_at is not None:
            decode_s = max((last_token_at or finished_at) - first_token_at, 1e-9)
        page_elapsed_s = max(finished_at - started_at, 1e-9)

        return RunResult(
            model=model,
            ok=True,
            status=resp.status,
            ttft_s=(first_token_at - started_at) if first_token_at is not None else None,
            total_s=finished_at - started_at,
            output_tokens=output_tokens,
            tps=(output_tokens / decode_s) if decode_s is not None else None,
            chunk_count=chunk_count,
            page_tps=chunk_count / page_elapsed_s,
        )
    except Exception as exc:
        return RunResult(
            model=model,
            ok=False,
            status=None,
            ttft_s=None,
            total_s=time.perf_counter() - started_at,
            output_tokens=0,
            tps=None,
            error=str(exc),
        )
    finally:
        if conn is not None:
            conn.close()


def fmt_s(value: Optional[float]) -> str:
    return "-" if value is None else f"{value:.3f}"


def print_result(result: RunResult) -> None:
    status = result.status if result.status is not None else "-"
    tps = "-" if result.tps is None else f"{result.tps:.2f}"
    page_tps = "-" if result.page_tps is None else f"{result.page_tps:.2f}"
    ok = "ok" if result.ok else "fail"
    print(
        f"{result.model}\t{ok}\tstatus={status}\t"
        f"ttft={fmt_s(result.ttft_s)}s\ttotal={fmt_s(result.total_s)}s\t"
        f"tokens={result.output_tokens}\ttps={tps}\t"
        f"chunks={result.chunk_count}\tpage_tps={page_tps}"
    )
    if result.error:
        print(f"  error: {result.error}", file=sys.stderr)


def print_summary(model: str, results: List[RunResult]) -> None:
    good = [r for r in results if r.ok and r.ttft_s is not None and r.tps is not None]
    if not good:
        print(f"\n{model}: no successful streaming runs")
        return

    ttfts = [r.ttft_s for r in good if r.ttft_s is not None]
    tps_values = [r.tps for r in good if r.tps is not None]
    page_tps_values = [r.page_tps for r in good if r.page_tps is not None]
    totals = [r.total_s for r in good if r.total_s is not None]
    tokens = [r.output_tokens for r in good]

    print(f"\n{model} summary ({len(good)}/{len(results)} successful)")
    print(f"  ttft_s: avg={statistics.mean(ttfts):.3f} p50={percentile(ttfts, 0.50):.3f} p95={percentile(ttfts, 0.95):.3f}")
    print(f"  tps:    avg={statistics.mean(tps_values):.2f} p50={percentile(tps_values, 0.50):.2f} p95={percentile(tps_values, 0.95):.2f}")
    if page_tps_values:
        print(f"  page_tps: avg={statistics.mean(page_tps_values):.2f} p50={percentile(page_tps_values, 0.50):.2f} p95={percentile(page_tps_values, 0.95):.2f}")
    print(f"  total_s avg={statistics.mean(totals):.3f}, tokens avg={statistics.mean(tokens):.1f}")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Benchmark TTFT and decode tokens/sec for an OpenAI-compatible chat completions endpoint."
    )
    parser.add_argument("--endpoint", default=DEFAULT_ENDPOINT)
    parser.add_argument("--model", action="append", dest="models", required=True, help="Model name. Repeat for multiple models.")
    parser.add_argument("--api-key", default=os.environ.get("DASHSCOPE_API_KEY") or os.environ.get("OPENAI_API_KEY"))
    parser.add_argument("--prompt", default="Write a concise explanation of how transformer attention works.")
    parser.add_argument("--max-tokens", type=int, default=256)
    parser.add_argument("--temperature", type=float, default=0.0)
    parser.add_argument("--include-usage", action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument(
        "--endpoint-page-mode",
        action="store_true",
        help="Match the endpoint page request shape: only model, messages, and stream=true.",
    )
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=180.0)
    args = parser.parse_args()
    if args.endpoint_page_mode:
        args.max_tokens = None
        args.temperature = None
        args.include_usage = False
    return args


def main() -> int:
    args = parse_args()
    all_results: Dict[str, List[RunResult]] = {model: [] for model in args.models}

    for model in args.models:
        for run_idx in range(args.runs):
            print(f"running model={model} run={run_idx + 1}/{args.runs}", file=sys.stderr)
            result = run_once(args, model)
            all_results[model].append(result)
            print_result(result)

    for model, results in all_results.items():
        print_summary(model, results)

    return 0 if all(r.ok for results in all_results.values() for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
