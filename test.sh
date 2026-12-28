#!/usr/bin/env bash
# End-to-end test. Needs both services running with ADMIN_KEY=a PARTNER_KEY=p.
set -e
c() { curl -s -m 5 "$@"; echo; }
KEY=$(c -H 'X-API-Key: a' -d '{"name":"Shop"}' localhost:8080/merchants | grep -o '"api_key":"[^"]*' | cut -d'"' -f4)
ID=$(c -H "X-API-Key: $KEY" -d '{"phone":"254700000000","price":3000000,"months":3,"income":6000000,"consent":true,"accepted_total":3150000}' localhost:8080/checkouts | grep -o '"id":"[^"]*' | cut -d'"' -f4)
c -X POST -H 'X-API-Key: p' localhost:8080/plans/$ID/activate
for n in 1 2; do c -H 'X-API-Key: p' -d "{\"ref\":\"R-$ID\",\"amount\":1000}" localhost:8080/plans/$ID/payments; done
c -H "X-API-Key: $KEY" localhost:8080/settlements
# decline path: a declined plan leaves the queue and the settlement unchanged
ID2=$(c -H "X-API-Key: $KEY" -d '{"phone":"254700000001","price":1000000,"months":3,"income":6000000,"consent":true,"accepted_total":1050000}' localhost:8080/checkouts | grep -o '"id":"[^"]*' | cut -d'"' -f4)
c -H 'X-API-Key: p' localhost:8080/plans/pending
c -X POST -H 'X-API-Key: p' localhost:8080/plans/$ID2/decline
c -X POST -H 'X-API-Key: p' localhost:8080/plans/$ID2/activate
c -H "X-API-Key: $KEY" localhost:8080/settlements
c -H "X-API-Key: $KEY" -d '{"price":3000000,"months":3}' localhost:8080/quotes
c -H "X-API-Key: $KEY" localhost:8080/plans
# returns: refund the approved plan, after which nothing is owed to the shop
c -X POST -H 'X-API-Key: p' localhost:8080/plans/$ID/refund
c -H "X-API-Key: $KEY" localhost:8080/settlements
