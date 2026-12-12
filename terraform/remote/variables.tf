# All of these come from the hub (`hub remote certs`); apply.ps1 writes them
# to hub.auto.tfvars.json, which is gitignored. Certificates only: the keys
# stay on the hub.

variable "hub_id" {
  description = "The hub's relay id: 16 hex digits of its CA's SHA-256."
  type        = string
  validation {
    condition     = can(regex("^[0-9a-f]{16}$", var.hub_id))
    error_message = "hub_id is 16 lowercase hex digits."
  }
}

variable "ca_pem" {
  description = "The hub's CA certificate. Phones' certificates are signed by it."
  type        = string
}

variable "verification_pem" {
  description = "A certificate signed by the hub CA whose common name is this account's IoT registration code: proof the hub holds the CA key."
  type        = string
}

variable "hub_relay_cert_pem" {
  description = "The certificate the hub logs in to IoT Core with, signed by its CA."
  type        = string
}
