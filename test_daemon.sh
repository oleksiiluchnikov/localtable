#!/usr/bin/env bash
# Test script for localtable daemon

set -euo pipefail

echo "=== Airtable Cache Daemon Test ==="
echo ""

# Colors
GREEN='\033[0;32m'
RED='\033[0;31m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

# Check if daemon is running
if ! pgrep -f "localtable" > /dev/null; then
    echo -e "${RED}✗ Daemon not running${NC}"
    echo ""
    echo "Start with one of:"
    echo "  1. Full daemon:        localtable daemon"
    echo "  2. HTTP only:          localtable serve --port 8899"
    echo ""
    echo "Make sure AIRTABLE_API_KEY is set:"
    echo "  export AIRTABLE_API_KEY='<set in your shell or secret store>'"
    exit 1
fi

echo -e "${GREEN}✓ Daemon is running${NC}"
echo ""

# Test 1: Health check
echo "Test 1: Health Check"
HEALTH=$(curl -s http://localhost:8899/_local/health 2>/dev/null)
if printf '%s' "$HEALTH" | jq -e '.status == "ok"' > /dev/null 2>&1; then
    echo -e "${GREEN}✓ Health check passed${NC}"
    echo "  Version: $(printf '%s' "$HEALTH" | jq -r '.version')"
else
    echo -e "${RED}✗ Health check failed${NC}"
    echo "  Is daemon running in HTTP mode?"
fi
echo ""

# Test 2: Set cache
echo "Test 2: Set Cache Entry"
SET_RESULT=$(curl -s -X POST http://localhost:8899/_local/cache/bases/app_test/tables/tbl_test \
  -H "Content-Type: application/json" \
  -d '{"records": [{"id": "rec_1", "fields": {"Name": "Test Item", "Status": "Active"}, "createdTime": "2024-01-01T00:00:00.000Z"}, {"id": "rec_2", "fields": {"Name": "Another Item", "Status": "Pending"}, "createdTime": "2024-01-01T00:00:00.000Z"}], "ttl": 3600}' 2>/dev/null)

if printf '%s' "$SET_RESULT" | jq -e '.success == true' > /dev/null 2>&1; then
    echo -e "${GREEN}✓ Cache set successful${NC}"
else
    echo -e "${RED}✗ Cache set failed${NC}"
    echo "  Response: $SET_RESULT"
fi
echo ""

# Test 3: Get cache
echo "Test 3: Get Cache Entry"
GET_RESULT=$(curl -s http://localhost:8899/v0/app_test/tbl_test 2>/dev/null)
if printf '%s' "$GET_RESULT" | jq -e '.records | length > 0' > /dev/null 2>&1; then
    echo -e "${GREEN}✓ Record fetch successful${NC}"
    echo "  Records: $(printf '%s' "$GET_RESULT" | jq '.records | length')"
    echo "  Sample record: $(printf '%s' "$GET_RESULT" | jq -r '.records[0].fields.Name')"
else
    echo -e "${YELLOW}⚠ No records returned${NC}"
    echo "  Records: $(printf '%s' "$GET_RESULT" | jq '.records | length // 0')"
fi
echo ""

# Test 4: Stats
echo "Test 4: Cache Statistics"
STATS=$(curl -s http://localhost:8899/_local/stats 2>/dev/null)
echo "  memory Cache:"
echo "    Hits: $(printf '%s' "$STATS" | jq '.memory.hits')"
echo "    Misses: $(printf '%s' "$STATS" | jq '.memory.misses')"
echo "    Entries: $(printf '%s' "$STATS" | jq '.memory.entries')"
echo "    Size: $(printf '%s' "$STATS" | jq '.memory.size_bytes') bytes"
echo "  Overall:"
echo "    Hit Rate: $(printf '%s' "$STATS" | jq '.hit_rate')"
echo "    Total Requests: $(printf '%s' "$STATS" | jq '.total_requests')"
echo ""

# Test 5: Invalidate specific table
echo "Test 5: Invalidate Cache Entry"
DEL_RESULT=$(curl -s -X DELETE http://localhost:8899/_local/cache/bases/app_test/tables/tbl_test 2>/dev/null)

if printf '%s' "$DEL_RESULT" | jq -e '.success == true' > /dev/null 2>&1; then
    echo -e "${GREEN}✓ Cache entry invalidated${NC}"
else
    echo -e "${RED}✗ Cache invalidation failed${NC}"
fi
echo ""

# Test 6: Clear all cache
echo "Test 6: Clear All Cache"
CLEAR_RESULT=$(curl -s -X POST http://localhost:8899/_local/cache/clear \
  -H "Content-Type: application/json" \
  -d '{"scope": "all"}' 2>/dev/null)

if printf '%s' "$CLEAR_RESULT" | jq -e '.success == true' > /dev/null 2>&1; then
    echo -e "${GREEN}✓ Cache cleared${NC}"
    echo "  Deleted entries: $(printf '%s' "$CLEAR_RESULT" | jq '.deleted_entries')"
else
    echo -e "${RED}✗ Cache clear failed${NC}"
fi
echo ""

# Final stats
echo "Test 7: Final Statistics"
FINAL_STATS=$(curl -s http://localhost:8899/_local/stats 2>/dev/null)
echo "  memory Entries: $(printf '%s' "$FINAL_STATS" | jq '.memory.entries')"
echo "  storage Entries: $(printf '%s' "$FINAL_STATS" | jq '.storage.entries')"
echo ""

echo "=== All Tests Complete ==="
echo ""
echo "Check daemon logs with: localtable logs --follow"
