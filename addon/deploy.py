#!/usr/bin/env python3
"""Деплой аддона music_discord_bots на Home Assistant из CI (websocket supervisor/api).
Секреты только из окружения CI, в логи не печатаются.
Нужно: HA_URL, HA_TOKEN, DISCORD_BOT_TOKEN_* (любое число), ALLOWED_CHANNELS (id голосовых каналов
через запятую; пусто = деплой пропускается, боты не должны лезть в боевые каналы), ADDON_VERSION."""
import asyncio, json, os, sys, time
import websockets

REPO = "https://github.com/ANIname/music-discord-bot"
SUFFIX = "music_discord_bots"


class Ha:
    def __init__(self, ws):
        self.ws, self.n = ws, 0

    async def call(self, endpoint, method="get", data=None):
        self.n += 1
        msg = {"id": self.n, "type": "supervisor/api", "endpoint": endpoint, "method": method}
        if data is not None:
            msg["data"] = data
        await self.ws.send(json.dumps(msg))
        while True:
            r = json.loads(await self.ws.recv())
            if r.get("id") == self.n:
                if not r.get("success"):
                    raise RuntimeError(f"{method} {endpoint}: {json.dumps(r.get('error', r))[:300]}")
                return r.get("result")


async def soft(ha, endpoint):
    try:
        await ha.call(endpoint, "post")
    except RuntimeError as e:
        print("предупреждение (продолжаем ждать):", e)


async def find(ha):
    res = await ha.call("/store")
    a = next((a for a in res["addons"] if a["slug"].endswith("_" + SUFFIX)), None)
    if a and a.get("installed"):
        info = await ha.call(f"/addons/{a['slug']}/info")
        a = {**a, "current": info["version"]}
    return a


async def main():
    e = os.environ
    if not e.get("HA_TOKEN") or not e.get("HA_URL"):
        print("HA_URL/HA_TOKEN не заданы: деплой пропущен")
        return
    channels = [c.strip() for c in e.get("ALLOWED_CHANNELS", "").split(",") if c.strip()]
    tokens = [v for k, v in sorted(e.items()) if k.startswith("DISCORD_BOT_TOKEN_") and v]
    if not channels or not tokens:
        print(f"деплой пропущен: каналов {len(channels)}, токенов {len(tokens)} (нужны оба)")
        return
    url = e["HA_URL"].rstrip("/").replace("https://", "wss://").replace("http://", "ws://")
    async with websockets.connect(url + "/api/websocket", max_size=None) as ws:
        await ws.recv()
        await ws.send(json.dumps({"type": "auth", "access_token": e["HA_TOKEN"]}))
        if json.loads(await ws.recv()).get("type") != "auth_ok":
            raise SystemExit("HA отклонил токен")
        ha = Ha(ws)
        if e.get("GHCR_USER") and e.get("GHCR_TOKEN"):
            await ha.call("/docker/registries", "post", {"ghcr.io": {"username": e["GHCR_USER"], "password": e["GHCR_TOKEN"]}})
        repos = await ha.call("/store/repositories")
        if not any(r.get("source") == REPO for r in repos):
            await ha.call("/store/repositories", "post", {"repository": REPO})
        want = e["ADDON_VERSION"]
        for _ in range(6):
            try:
                await ha.call("/store/reload", "post")
            except RuntimeError as err:
                print("предупреждение:", err)
            a = await find(ha)
            if a and (a.get("version_latest") or a.get("version")) == want:
                break
            time.sleep(10)
        else:
            raise SystemExit(f"в каталоге нет версии {want}")
        slug = a["slug"]
        if not a.get("installed"):
            await soft(ha, f"/store/addons/{slug}/install")
        elif a.get("current") != want:
            await soft(ha, f"/store/addons/{slug}/update")
        for _ in range(30):
            info = await ha.call(f"/addons/{slug}/info")
            if info["version"] == want:
                break
            await asyncio.sleep(10)
        else:
            raise SystemExit(f"аддон не дошёл до версии {want}: смотрите журнал Supervisor")
        options = {
            "discord_tokens": tokens,
            "allowed_channels": channels,
            "radio_ids": [x for x in e.get("RADIO_IDS", "").split(",") if x.strip()],
            "default_volume": 5,
            "mqtt_host": e.get("MQTT_HOST", "core-mosquitto"),
            "mqtt_user": e.get("MQTT_USER", ""),
            "mqtt_password": e.get("MQTT_PASSWORD", ""),
        }
        await ha.call(f"/addons/{slug}/options", "post", {"options": options})
        await ha.call(f"/addons/{slug}/restart", "post")
        await asyncio.sleep(15)
        info = await ha.call(f"/addons/{slug}/info")
        print("состояние:", info["state"], "версия:", info["version"])
        if info["state"] != "started":
            sys.exit("аддон не запустился: смотрите лог аддона в HA")


try:
    asyncio.run(main())
except RuntimeError as err:
    sys.exit(str(err))
