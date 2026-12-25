"""Run against a disposable cluster with tests/sdks.py."""

import os
import unittest
import uuid

from atoll import AtollError, Client


class ClientTests(unittest.TestCase):
    def test_rejects_insecure_origins(self):
        for endpoint in (
            "http://host",
            "https://u:p@host",
            "https://host/test",
            "file:///tmp",
        ):
            with self.assertRaises(ValueError):
                Client(endpoint, "a" * 64, "unused")

    @unittest.skipUnless(os.getenv("ATOLL_URL"), "requires a live peer")
    def test_native(self):
        url = os.environ["ATOLL_URL"]
        ca = os.environ["ATOLL_CA"]
        db = Client(url, os.environ["ATOLL_TOKEN"], ca, timeout=10)
        self.assertTrue(db.status()["ready"])
        self.assertTrue(db.tables()["tables"])
        with self.assertRaises(AtollError) as denied:
            db.checksums("orders")
        self.assertEqual(denied.exception.code, "42501")
        if token := os.getenv("ATOLL_TEST_ADMIN"):
            admin = Client(url, token, ca, timeout=10)
            checks = admin.checksums("orders", [1])
            self.assertEqual(checks["algorithm"], "atoll-rows-v1")
            self.assertEqual(len(checks["groups"]), 1)
            self.assertRegex(checks["groups"][0]["sha256"], "^[a-f0-9]{64}$")
        key = {"customer_id": "sdk-py", "id": "9007199254740993"}
        rid = uuid.uuid4()
        row = {**key, "status": "🍎"}
        with db.changes("orders", snapshot=True, filter=key) as events:
            ready = next(e for e in events if e["kind"] == "ready")
            saved = db.write("orders", "upsert", [row], request_id=rid)
            self.assertEqual(saved, db.write("orders", "upsert", [row], request_id=rid))
            changed = next(events)
            self.assertEqual(changed["request_id"], str(rid))
            self.assertEqual(changed["changes"][0]["rows"][0]["status"], "🍎")
        with db.changes("orders", cursor=ready["cursor"], filter=key) as replay:
            self.assertEqual(next(replay), changed)
            self.assertEqual(next(replay)["kind"], "ready")
        self.assertEqual(db.scan("orders", key)["rows"][0]["id"], key["id"])
        self.assertEqual(
            db.sql("SELECT id FROM orders WHERE customer_id=$1", ["sdk-py"])["rows"],
            [[key["id"]]],
        )
        with self.assertRaises(AtollError) as error:
            db.write("orders", "insert", [row])
        self.assertEqual(error.exception.code, "23505")
        outcome = db.pipeline(
            [
                {
                    "table": "orders",
                    "mode": mode,
                    "rows": [row],
                    "request_id": uuid.uuid4(),
                }
                for mode in ("insert", "upsert")
            ]
        )
        self.assertEqual(outcome[0]["code"], "23505")
        self.assertEqual(outcome[1]["affected"], 1)
        db.transaction([{"table": "orders", "mode": "delete", "rows": [key]}])
        self.assertFalse(db.scan("orders", key)["rows"])


if __name__ == "__main__":
    unittest.main()
