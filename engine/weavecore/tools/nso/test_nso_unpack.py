# SPDX-License-Identifier: GPL-3.0-or-later
"""Focused tests for the NSO preparation layer. Run: python -m unittest discover tools/nso"""
import os
import struct
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import nso_unpack as nso


def nso_image(segs, flags=0, hashes=None):
    """A synthetic NSO whose three segments are raw stored bytes."""
    header = bytearray(nso.HEADER_SIZE)
    header[:4] = b'NSO0'
    struct.pack_into('<I', header, 0x0C, flags)
    header[0x40:0x54] = bytes(range(20))
    off = nso.HEADER_SIZE
    for i, (payload, mem_size) in enumerate(segs):
        struct.pack_into('<III', header, nso.SEG_HDR[i], off, 0x1000 + i * 0x1000, mem_size)
        struct.pack_into('<I', header, nso.SEG_FILE_SIZE[i], len(payload))
        off += len(payload)
    for i, digest in enumerate(hashes or []):
        header[nso.SEG_HASH + 32 * i:nso.SEG_HASH + 32 * (i + 1)] = digest
    return bytes(header) + b''.join(payload for payload, _ in segs)


class NsoValidationTests(unittest.TestCase):
    def test_uncompressed_segments_round_trip(self):
        original = nso_image([(b'abc', 3), (b'de', 2), (b'fghi', 4)])
        out, flags = nso.unpack(original, 'fixture/main')
        self.assertEqual(flags, 0)
        self.assertEqual(out, original)
        self.assertEqual(len(out), nso.HEADER_SIZE + 9)

    def test_header_shorter_than_nso_is_named(self):
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(b'NSO0', 'short/main')
        self.assertIn('short/main', str(caught.exception))
        self.assertIn('header', str(caught.exception))

    def test_truncated_segment_is_reported_before_decompression(self):
        original = nso_image([(b'abc', 3), (b'de', 2), (b'fghi', 4)])
        truncated = bytearray(original)
        payload_start = nso.HEADER_SIZE
        struct.pack_into('<I', truncated, nso.SEG_FILE_SIZE[0], 0x1000)
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(bytes(truncated[:payload_start + 8]), 'truncated/main')
        message = str(caught.exception)
        self.assertIn('truncated/main', message)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('truncated', message)
        self.assertIn('incomplete', message)

    def test_compressed_decoder_error_keeps_the_segment_and_source(self):
        class FakeZbic:
            @staticmethod
            def decompress(_blob):
                raise RuntimeError('Data corruption detected')

        original = nso_image([(b'\x00\x00\x00\x00', 64), (b'', 0), (b'', 0)], flags=0x81)
        with mock.patch.dict(sys.modules, {'zbic': FakeZbic}):
            with self.assertRaises(nso.NsoError) as caught:
                nso.unpack(original, 'staged/main')
        message = str(caught.exception)
        self.assertIn('staged/main', message)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('ZBIC', message)
        self.assertIn('Data corruption detected', message)

    def test_a_valid_zbic_segment_decompresses_and_clears_the_flag(self):
        class FakeZbic:
            @staticmethod
            def decompress(blob):
                assert blob == b'Z' * 9
                return b'hello world'

        original = nso_image([(b'Z' * 9, 11), (b'', 0), (b'', 0)], flags=0x81)
        with mock.patch.dict(sys.modules, {'zbic': FakeZbic}):
            out, flags = nso.unpack(original, 'compressed/main')
        self.assertEqual(flags, 0x81)
        self.assertEqual(out[nso.HEADER_SIZE:nso.HEADER_SIZE + 11], b'hello world')
        self.assertEqual(len(out), nso.HEADER_SIZE + 11, 'the compressed bytes must not be kept')
        # The rebuilt header describes stored bytes, not a compressed stream.
        self.assertEqual(struct.unpack_from('<I', out, 0x0C)[0] & 0x87, 0)
        self.assertEqual(
            struct.unpack_from('<I', out, nso.SEG_FILE_SIZE[0])[0], 11
        )

    def test_two_real_zbic_segments_decompress_and_rebuild(self):
        try:
            import zbic
        except ImportError:
            self.skipTest('zbic is not installed; the release job installs it')
        text = (b'function text segment: ' * 97) + b'end'
        rodata = bytes(range(256)) * 11
        payloads = [zbic.compress(text), zbic.compress(rodata), b'']
        original = nso_image(
            [(payloads[0], len(text)), (payloads[1], len(rodata)), (b'', 0)],
            flags=0x83,
        )
        out, flags = nso.unpack(original, 'real-zbic/main')
        self.assertEqual(flags, 0x83)
        self.assertEqual(out[nso.HEADER_SIZE:nso.HEADER_SIZE + len(text)], text)
        start = nso.HEADER_SIZE + len(text)
        self.assertEqual(out[start:start + len(rodata)], rodata)
        self.assertEqual(len(out), nso.HEADER_SIZE + len(text) + len(rodata))
        self.assertEqual(struct.unpack_from('<I', out, 0x0C)[0] & nso.COMPRESSION_MASK, 0)

    def test_a_truncated_real_zbic_segment_names_the_file_and_segment(self):
        try:
            import zbic
        except ImportError:
            self.skipTest('zbic is not installed; the release job installs it')
        text = b'a real ZBIC stream, cut short\n' * 64
        payload = zbic.compress(text)
        original = nso_image([(payload[:-9], len(text)), (b'', 0), (b'', 0)], flags=0x81)
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(original, 'damaged-zbic/main')
        message = str(caught.exception)
        self.assertIn('damaged-zbic/main', message)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('ZBIC', message)

    def test_overlapping_file_segments_are_refused_before_decompression(self):
        original = nso_image([(b'abcdef', 6), (b'ghij', 4), (b'', 0)])
        patched = bytearray(original)
        second = nso.HEADER_SIZE + 3
        struct.pack_into('<I', patched, nso.SEG_HDR[1], second)
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(bytes(patched), 'overlap/main')
        message = str(caught.exception)
        self.assertIn('overlap/main', message)
        self.assertIn('overlapping segments', message)
        self.assertIn('segment 1 (rodata)', message)

    def test_an_uncompressed_flag_with_a_different_stored_size_is_refused(self):
        # The flags say uncompressed, but the segment stores 4 bytes for a
        # 3-byte memory size. A header that overstates the plain data must not
        # be copied through as valid.
        original = nso_image([(b'abcd', 3), (b'', 0), (b'', 0)])
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(original, 'stale/main')
        message = str(caught.exception)
        self.assertIn('stale/main', message)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('not marked compressed', message)

    def test_a_segment_inside_the_header_is_refused(self):
        original = nso_image([(b'abc', 3), (b'', 0), (b'', 0)])
        patched = bytearray(original)
        struct.pack_into('<I', patched, nso.SEG_HDR[0], 0x80)
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(bytes(patched), 'overlap/main')
        message = str(caught.exception)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('inside the', message)

    def test_a_segment_without_stored_bytes_is_refused(self):
        original = nso_image([(b'', 4), (b'', 0), (b'', 0)])
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(original, 'empty/main')
        message = str(caught.exception)
        self.assertIn('segment 0 (text)', message)
        self.assertIn('no stored bytes', message)

    def test_hash_mismatch_is_a_damaged_dump(self):
        original = nso_image([(b'abc', 3), (b'', 0), (b'', 0)], flags=0x08, hashes=[b'\x00' * 32])
        with self.assertRaises(nso.NsoError) as caught:
            nso.unpack(original, 'hashed/main')
        self.assertIn('segment 0 (text)', str(caught.exception))
        self.assertIn('SHA-256 does not match', str(caught.exception))


if __name__ == '__main__':
    unittest.main()
