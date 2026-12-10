#!/usr/bin/env python3
"""Seed a RapRouter SQLite database for benchmarks.

The gateway has no headless "create provider" CLI, and the dashboard API needs
a session token, so the harness writes rows straight into the same schema the
dashboard would (see crates/store/migrations/schema.sql).

Seeds:
  * provider  : type `openai`, base_url pointing at bench/mock_upstream.py
  * model     : one enabled+valid provider_model, alias `bench-model`
  * api key   : sha256-hex hashed, unrestricted, no quota/rpm limits
"""
import argparse
import hashlib
import sqlite3
import sys

API_KEY_ID = "bench-key"
PROVIDER_ID = "bench-provider"


def seed(db_path, base_url, api_key, provider_name, model_id, alias, price=False):
    conn = sqlite3.connect(db_path)
    conn.execute("PRAGMA foreign_keys = ON")
    key_hash = hashlib.sha256(api_key.encode()).hexdigest()
    cur = conn.cursor()
    cur.execute(
        """
        INSERT INTO providers
            (id, name, type, api_key, base_url, priority_weight, is_active, is_valid)
        VALUES (?, ?, 'openai', 'bench-upstream-key', ?, 1, 1, 1)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            type = excluded.type,
            api_key = excluded.api_key,
            base_url = excluded.base_url,
            is_active = 1,
            is_valid = 1
        """,
        (PROVIDER_ID, provider_name, base_url),
    )
    cur.execute(
        """
        INSERT INTO provider_models
            (id, provider_id, model_id, display_name, is_valid, alias, enabled, source)
        VALUES (?, ?, ?, ?, 1, ?, 1, 'fetch')
        ON CONFLICT(provider_id, model_id) DO UPDATE SET
            display_name = excluded.display_name,
            is_valid = 1,
            alias = excluded.alias,
            enabled = 1
        """,
        (f"{PROVIDER_ID}-{model_id}", PROVIDER_ID, model_id, model_id, alias),
    )
    cur.execute(
        """
        INSERT INTO api_keys (id, key_hash, name, is_active)
        VALUES (?, ?, 'bench-key', 1)
        ON CONFLICT(id) DO UPDATE SET
            key_hash = excluded.key_hash,
            is_active = 1
        """,
        (API_KEY_ID, key_hash),
    )
    if price:
        cur.execute(
            """
            INSERT OR REPLACE INTO model_prices
                (id, provider_id, model_id, input_micro_per_mtok,
                 output_micro_per_mtok, effective_from)
            VALUES (?, ?, ?, 1000000, 2000000, '2025-01-01 00:00:00')
            """,
            (f"{PROVIDER_ID}-{model_id}-price", PROVIDER_ID, model_id),
        )
    conn.commit()
    count = cur.execute("SELECT COUNT(*) FROM provider_models WHERE enabled = 1").fetchone()[0]
    conn.close()
    print(
        f"[seed] db={db_path} provider={provider_name} model={alias or model_id} "
        f"enabled_models={count}",
        file=sys.stderr,
    )


def main():
    ap = argparse.ArgumentParser(description="Seed RapRouter benchmark DB")
    ap.add_argument("--db", required=True)
    ap.add_argument("--base-url", required=True)
    ap.add_argument("--api-key", default="sk-bench-0123456789abcdef")
    ap.add_argument("--provider-name", default="mockup")
    ap.add_argument("--model", default="bench-model")
    ap.add_argument("--alias", default="bench-model")
    ap.add_argument("--price", action="store_true", help="also seed model_prices rows")
    args = ap.parse_args()
    seed(
        args.db,
        args.base_url.rstrip("/"),
        args.api_key,
        args.provider_name,
        args.model,
        args.alias,
        args.price,
    )


if __name__ == "__main__":
    main()
