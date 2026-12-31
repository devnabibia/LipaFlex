export interface Instalment { number: number; due: string; amount: number }
export interface Quote { price: number; fee: number; total: number; instalments: Instalment[] }
export interface CheckoutSession { merchant: string; price: number; months: number; expires_at: string }
export interface Application { id: string; status: string; price: number; total: number; instalments: Instalment[] }

export type PlanStatus = "pending_partner" | "active" | "completed" | "declined" | "cancelled";
export interface Plan { id: string; phone: string; price: number; balance: number; status: PlanStatus; date: string; overdue: boolean }
export interface Settlements { plans: number; gross: number; commission: number; net: number; savings_net: number; savings_commission: number; savings_direct: boolean }

export type GoalStatus = "invited" | "saving" | "ready" | "collected" | "cancelled";
export interface Goal { id: string; phone: string; item: string; status: GoalStatus; price: number; saved: number; refund_due: boolean }
export interface CustomerGoal { pay: boolean; id: string; merchant: string; item: string; status: GoalStatus; price: number; saved: number; code: string }

export interface Merchant { id: number; name: string; email: string; status: "pending" | "active" | "suspended" }
export interface MpesaException { id: number; goal_id: string; amount: number; checkout_id: string | null; receipt: string | null; date: string }
