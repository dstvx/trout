"""Run as the PTY child of an isolated --frame-channel terminal."""
import array
import fcntl
import os
import socket
import struct


def exchange(channel, data, fds=()):
    rights = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', fds))] if fds else []
    channel.sendmsg([data], rights)
    while True:
        serial, status = struct.unpack('<II', channel.recv(8))
        if status != 2:  # Asynchronous release of a previously accepted buffer.
            return serial, status


with socket.socket(fileno=int(os.environ['TROUT_FRAME_FD'])) as channel:
    channel.settimeout(3)
    frame = struct.pack('<5I', 1, 7, 2, 2, 8)
    # EOF on the nonblocking pipe proves that all copies of its write end
    # were closed, including any descriptors delivered before truncation.
    for data, count in [(frame[:-1], 1), (frame + b'x', 1), (frame, 2), (frame, 32)]:
        read, write = os.pipe2(os.O_NONBLOCK)
        try:
            assert exchange(channel, data, [write] * count) == (0, 0)
        finally:
            os.close(write)
        try:
            assert os.read(read, 1) == b''
        finally:
            os.close(read)
    assert exchange(channel, frame) == (7, 0)
    with os.fdopen(os.memfd_create('trout-test', os.MFD_ALLOW_SEALING), 'wb', buffering=0) as file:
        file.write(bytes(16))
        fd = file.fileno()
        assert exchange(channel, frame, [fd]) == (7, 0)
        fcntl.fcntl(fd, fcntl.F_ADD_SEALS,
                    fcntl.F_SEAL_WRITE | fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW)
        for stride in (4, 12):
            assert exchange(channel, struct.pack('<5I', 1, 8, 2, 2, stride), [fd]) == (8, 0)
        assert exchange(channel, frame, [fd]) == (7, 1)
    assert exchange(channel, struct.pack('<5I', 0, 9, 0, 0, 0)) == (9, 1)
