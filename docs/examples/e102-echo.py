# WebSocket echo server for docs/examples/e102.html (needs `pip install websockets`):
#   python3 docs/examples/e102-echo.py & starfish render docs/examples/e102.html -o e102.png
import asyncio

import websockets


async def echo(ws):
    async for message in ws:
        await ws.send(message)


async def main():
    async with websockets.serve(echo, "127.0.0.1", 28765):
        await asyncio.Future()


asyncio.run(main())
