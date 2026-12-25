# Atoll for Python

Python 3.10+ with no third-party dependencies. Install the wheel from the
[Atoll release](https://gitlab.com/digitalxero/atoll/-/releases), or run
`python3 -m pip install ./clients/python` from the source tree.

```python
import os
from atoll import Client

db = Client(os.environ["ATOLL_URL"], os.environ["ATOLL_TOKEN"], os.environ["ATOLL_CA"])
db.write("orders", "upsert", [{"customer_id": "demo", "id": "42", "status": "sent"}])
print(db.sql("SELECT * FROM orders WHERE customer_id=$1", ["demo"]))
with db.changes("orders", snapshot=True) as changes:
    for event in changes:
        print(event["kind"])
        if event["kind"] == "reset":
            break
```

Keep the cursor after applying each ready or change event. Reconnect with
`db.changes("orders", cursor=saved)`. On reset or SQLSTATE 72000 discard local
state and request a fresh snapshot. Retrying a write safely requires supplying
the same UUID as `request_id` and exactly the same input within the receipt
window. Use strings for bigint IDs and exact decimals. Keep tokens on trusted
machines in the assigned placement.
