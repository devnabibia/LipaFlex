# Pilot deployment (Ubuntu server with Docker)
1. Point your domain's A record at the server. Allow ports 22, 80 and 443.
2. Copy this folder over, then: `bash start.sh`
3. Turn on HTTPS: `echo DOMAIN=pay.example.com >> .env && docker compose --profile prod up -d`
4. Check: `curl https://pay.example.com/health`
5. Schedule `backup.sh` daily with cron and copy backups off the server.

## Required before real customers or money
- Signed licensed lender, integrated; separate key per lender
- Real SMS reminders (currently only logged)
- Tamper-resistant audit log storage
- Legal review (lending, data protection) and a security review
- A tested backup restore
