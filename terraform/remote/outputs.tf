output "iot_endpoint" {
  description = "Goes in hub.toml as [remote] endpoint; the hub tells paired phones."
  value       = data.aws_iot_endpoint.data.endpoint_address
}

output "hub_id" {
  value = var.hub_id
}
