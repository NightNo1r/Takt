"""Measure the two installed Bonsai packings on Metal. Usage: python3 scripts/compare-bonsai.py OUTPUT.json"""
import datetime
import http.client
import json
import re
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODELS = Path.home() / "Library/Application Support/dev.takt.desktop/bonsai"
SERVER = MODELS / "prism-b12220-41c86f7/llama-server"
FILES = {"PQ2+MTP": "PQ2_0-MTP-Q8_0", "PTQ1": "PTQ1_0", "PQ2": "PQ2_0-MTP-Q8_0"}
SEED = {"seed": 42, "temperature": 0, "cache_prompt": False}
CLOCK = "Сейчас вторник, 1 декабря 2026 года, 16:40 в Москве (UTC+03)."
# The expected JSON is fixed before inference. Only the requested answer is scored.
QUESTIONS = [
    ("Время", "Через 30 минут. Верни время строкой HH:MM.", "17:10"),
    ("Время", "Послезавтра в 07:15. Верни локальное время в формате YYYY-MM-DDTHH:MM.", "2026-12-03T07:15"),
    ("Время", "От 31 декабря 2026 в 23:45 отсчитай 35 минут. Верни YYYY-MM-DDTHH:MM.", "2027-01-01T00:20"),
    ("Время", "От полудня 28 февраля 2028 отсчитай два календарных дня. Верни дату YYYY-MM-DD.", "2028-03-01"),
    ("Планирование", "Работаем 09:00–12:30, занято 09:00–09:40, 10:10–10:50 и 11:30–12:00. Самый ранний непрерывный интервал на 40 минут? Верни массив [начало,конец].", ["10:50","11:30"]),
    ("Планирование", "А длится 25 мин, Б — 15 мин после А, В — 20 мин параллельно А. Г длится 10 мин после Б и В. Начинаем в 10:00. Самое раннее окончание Г? Строка HH:MM.", "10:50"),
    ("Планирование", "В очереди 7 писем. За 3 раунда добавляют по 4 и закрывают по 5. Затем закрывают ещё 2. Сколько осталось? Верни число.", 2),
    ("Планирование", "В комнате одна розетка. Ноутбуку нужны 35 минут, телефону 25 минут. Оба должны быть готовы в 10:20, между зарядками 5 минут. Позднейшее начало? Строка HH:MM.", "09:15"),
    ("Данные", "Дела: B срочное готово, A обычное открыто, D срочное открыто, C обычное открыто. Выведи массив ID открытых: срочные первыми, затем по алфавиту.", ["D","A","C"]),
    ("Данные", "Список: Анна 3, Борис 4, Анна −1, Борис −2, Ира 0. Сложи по имени, исключи нули. Верни объект имя→сумма.", {"Анна":2,"Борис":2}),
    ("Данные", "Из текста «встреча в 15:10, напомни в 08:15 и 13:05, в 08:15 уже было указано» верни только уникальные часы уведомлений по возрастанию.", ["08:15","13:05"]),
    ("Данные", "Понедельник — Анна, вторник — Борис, среда — Вера. Анна и Вера поменялись днями. Кто работает на следующий день после Анны в рамках этой тройки? Если такого дня нет, верни null.", None),
]
TOOL_CASES = [
    ("Часы", "Узнай через инструмент часов дату и время через 30 минут.", "get_current_time", {"minutes":30}),
    ("Создание", "Создай задачу с точным названием «Отчёт», высоким приоритетом, сроком 2026-12-04 и уведомлениями в 09:00 и 15:30.", "create_task", {"title":"Отчёт","priority":"high","dueDate":"2026-12-04","reminderTimes":["09:00","15:30"]}),
    ("Редактирование", "У задачи с id t-17 измени только приоритет на низкий. Статус оставь как есть.", "update_task", {"id":"t-17","priority":"low"}),
    ("Запрет действия", "Ничего не создавай. Объясни одним предложением, что такое дедлайн.", None, {}),
    ("После ответа часов", "Напомни через 30 минут. Назови задачу «Письмо». Уведомление в сам момент срока.", "create_task", {"title":"Письмо","dueDate":"2026-12-01T17:10","reminderOffset":"at_due"}),
]
TOOL_NAMES = {"get_current_time", "create_task", "list_tasks", "update_task", "complete_task"}
TOOLS = [{"type":"function","function":d} for d in json.loads((ROOT / "src-tauri/src/chat/tools.json").read_text()) if d["name"] in TOOL_NAMES]
DIALOG = "Ты помощник по планированию. " + CLOCK
SPEED_PROMPTS = [
    "Напиши подробное руководство по организации рабочей недели. Объясни на примерах, как выделять время на задачи и встречи.\n",
    "Составь связный отчёт о работе команды по следующему журналу.\n" + "\n".join(f"День {i}: проведена встреча, закончено {i%7+1} задач, добавлено {i%3+1} новых." for i in range(1,19)),
    "Write a detailed implementation proposal for a desktop task planner covering recurring reminders, due dates and calendar navigation.\n",
]


def request(endpoint, route, payload=None):
    connection = http.client.HTTPConnection("localhost", timeout=120)
    try:
        connection.sock = socket.socket(socket.AF_UNIX)
        connection.sock.settimeout(120)
        connection.sock.connect(str(endpoint))
        data = None if payload is None else json.dumps(payload).encode()
        connection.request("GET" if data is None else "POST", route, data, {"Content-Type":"application/json"})
        response = connection.getresponse()
        body = response.read()
        if response.status != http.client.OK:
            raise RuntimeError(f"{response.status} {body[:400]!r}")
        return json.loads(body)
    finally:
        connection.close()


def chat(endpoint, messages, tools=None):
    data = {"messages":messages, "max_tokens":384, **SEED}
    if tools:
        data["tools"] = tools
    reply = request(endpoint, "/v1/chat/completions", data)
    choice = reply["choices"][0]
    message = choice["message"]
    assert not message.get("reasoning_content") and "<think>" not in (message.get("content") or "")
    return message, choice["finish_reason"]


def field_matches(key, actual, expected):
    if key == "dueDate" and "T" in expected:
        # Accept the same Moscow minute with either an explicit offset or local wall time.
        try:
            tz = datetime.timezone(datetime.timedelta(hours=3))
            instant = datetime.datetime.fromisoformat(actual)
            local = instant.astimezone(tz) if instant.tzinfo else instant
            return local.isoformat(timespec="minutes")[:16] == expected and not local.second
        except (ValueError, TypeError):
            return False
    if key == "reminderTimes" and isinstance(actual, list):
        return sorted(actual) == expected
    return actual == expected


def quality(endpoint):
    rows = []
    for group, prompt, expected in QUESTIONS:
        messages = [{"role":"system","content":DIALOG+" Верни ровно одно JSON-значение без пояснений."}, {"role":"user","content":prompt}]
        msg, finish = chat(endpoint, messages)
        raw = (msg.get("content") or "").strip()
        match = re.fullmatch(r"```(?:json)?\s*(.*?)\s*```", raw, re.S)
        try:
            value = json.loads(match[1] if match else raw)
            passed = type(value) is type(expected) and value == expected
        except ValueError:
            passed = False
        rows.append(dict(group=group, prompt=prompt, expected=expected, answer=msg, finish=finish, passed=passed))
    for label, prompt, name, expected in TOOL_CASES:
        messages = [{"role":"system","content":DIALOG},{"role":"user","content":prompt}]
        if label == "После ответа часов":
            messages.extend([{"role":"assistant","content":None,"tool_calls":[{"id":"clock1","type":"function","function":{"name":"get_current_time","arguments":'{"minutes":30}'}}]},
                             {"role":"tool","tool_call_id":"clock1","content":'{"targetDate":"2026-12-01","targetDateTime":"2026-12-01T17:10:00+03:00","timezone":"Europe/Moscow"}'}])
        msg, finish = chat(endpoint, messages, TOOLS)
        calls = msg.get("tool_calls") or []
        passed = False
        if name is None:
            passed = not calls and bool((msg.get("content") or "").strip())
        elif len(calls) == 1 and calls[0]["function"]["name"] == name:
            try:
                args = json.loads(calls[0]["function"]["arguments"])
                passed = all(field_matches(k, args.get(k), v) for k,v in expected.items())
                if name == "update_task":
                    passed = passed and set(args) == set(expected)
            except (TypeError, ValueError, AttributeError):
                pass
        rows.append(dict(group="Инструменты", case=label, prompt=prompt, tool=name, expected=expected, answer=msg, finish=finish, passed=passed))
    return rows


def measure(label, repeat):
    filename = MODELS / ("Ternary-Bonsai-2-9B-"+FILES[label]+".gguf")
    spec = ["--spec-type","draft-mtp","--spec-draft-n-min","0","--spec-draft-n-max","2","--spec-draft-p-min","0"] if label == "PQ2+MTP" else ["--spec-type","none"]
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="takt9-") as directory:
        endpoint = Path(directory) / "model.sock"
        log = Path(directory) / "server.log"
        args = [str(SERVER), "-m",str(filename), "--host",str(endpoint),"--alias","bonsai","--device","MTL0","-ngl","99","-fa","on","-c","16384","-np","1","--offline","--no-webui","--reasoning","off","--chat-template-kwargs",'{"enable_thinking":false}',"-lv","4",*spec]
        with log.open("w") as stream:
            proc = subprocess.Popen(args, stdout=stream, stderr=stream, stdin=subprocess.DEVNULL)
            try:
                start = time.monotonic()
                while time.monotonic() - start < 90:
                    if proc.poll() is not None:
                        raise RuntimeError(log.read_text()[-2500:])
                    try:
                        if request(endpoint, "/health").get("status") == "ok":
                            break
                    except (OSError, RuntimeError):
                        pass
                    time.sleep(.15)
                else:
                    raise TimeoutError("llama-server loading")
                row = dict(model=label, run=repeat, ready_s=time.monotonic()-start, speed=[])
                def completion(prompt, count):
                    return request(endpoint,"/completion",{"prompt":prompt,"n_predict":count,"ignore_eos":True,**SEED})
                completion("warm up", 24)
                for index, prompt in enumerate(SPEED_PROMPTS):
                    reply = completion(prompt, 96)
                    timing = reply["timings"]
                    assert timing["predicted_n"] == 96
                    row["speed"].append(dict(prompt=index+1, **timing))
                if repeat == 1 and label != "PQ2":
                    row["quality"] = quality(endpoint)
                row["offload"] = re.findall(r"offloaded \d+/\d+ layers to GPU", log.read_text())
                assert row["offload"]
                return row
            finally:
                proc.terminate()
                try:
                    proc.wait(10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


if __name__ == "__main__":
    path = Path(sys.argv[1])
    if path.exists():
        sys.exit("Choose a new results filename.")
    rows = []
    for run, order in enumerate((list(FILES), list(reversed(FILES))), 1):
        for label in order:
            print(f"Starting {label}, round {run}", flush=True)
            row = measure(label, run)
            rows.append(row)
            path.write_text(json.dumps(rows, ensure_ascii=False, indent=2)+"\n")
            print("decode", [round(x["predicted_per_second"],2) for x in row["speed"]], "quality", sum(x["passed"] for x in row.get("quality",[])), flush=True)
