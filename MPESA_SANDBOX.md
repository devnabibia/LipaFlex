# Daraja sandbox integration checklist

LipaFlex's API is deployed in the Daraja-reachable Render environment, but M-Pesa credentials and an approved collection arrangement are not configured yet. Do not switch this integration to production until Safaricom and the licensed credit partner have approved the operating model.

## Sandbox setup

1. Sign in to the [Safaricom Daraja developer portal](https://developer.safaricom.co.ke/).
2. Create a sandbox application and enable the Lipa na M-Pesa Online / M-Pesa Express product.
3. Retrieve the sandbox Consumer Key, Consumer Secret and Lipa na M-Pesa Online Passkey from the app/test credentials.
4. Use the sandbox shortcode documented by Safaricom for STK Push (currently 174379). Do not substitute a live Paybill or Till.
5. Configure a publicly reachable HTTPS callback URL on the LipaFlex service. Use a dedicated unguessable callback token and do not expose it in the browser.
6. Keep all credentials in Render environment variables only. Never commit them, paste them into GitHub issues, or send them in chat.

## Integration requirements before enabling payment initiation

- OAuth access tokens must be cached and refreshed safely; do not request a new token for every payment.
- Use the STK Push endpoint only from the Rust server. The browser must never receive Consumer Secret or Passkey.
- Persist each CheckoutRequestID and the exact plan, phone and amount before processing a callback.
- Treat callbacks as untrusted input: validate the callback token, correlate CheckoutRequestID to a pending request, compare amount and phone, reject duplicates, and confirm transaction status with Safaricom before crediting a repayment.
- Store the M-Pesa receipt as a unique payment reference. Repeated callbacks must be idempotent.
- Never mark a plan paid because a browser says it was paid. Never collect or store a customer's M-Pesa PIN or OTP.
- Add reconciliation for requests with missing callbacks and a manual exception queue.

## Merchant collection model

A single shortcode/passkey collects into the account associated with that shortcode. For a multi-merchant platform, confirm the approved Safaricom arrangement before designing routing: merchants may need their own live Daraja apps/shortcodes, or LipaFlex may need a formal aggregator/partner arrangement. Do not route unrelated merchants' funds through a platform shortcode without written approval.

## Test cases

- Successful sandbox STK Push and callback.
- Customer cancels or enters an incorrect PIN.
- Callback arrives more than once.
- Callback arrives before the initiating request has been persisted (must not happen; transaction ordering test).
- Wrong callback token, CheckoutRequestID, amount or phone.
- Callback never arrives; status-query and reconciliation path.
- Network timeout after Safaricom accepted the request; retry must not create duplicate collections.
- Database unavailable during callback; callback is safely retried/reconciled.

## Required environment variables for the eventual adapter

The payment adapter should use these server-side values once implemented and reviewed:

- `MPESA_ENV=sandbox`
- `MPESA_CONSUMER_KEY`
- `MPESA_CONSUMER_SECRET`
- `MPESA_SHORTCODE`
- `MPESA_PASSKEY`
- `MPESA_CALLBACK_URL`
- `MPESA_CALLBACK_TOKEN`

Do not add placeholder or fake credentials to Render. Production values must be issued for the approved live shortcode and app.
