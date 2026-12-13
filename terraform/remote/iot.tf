data "aws_iot_endpoint" "data" {
  endpoint_type = "iot:Data-ATS"
}

# The hub CA. A phone's certificate is registered the first time it
# connects (just-in-time provisioning), with the thing and policy the
# template gives it. IoT Core drops that first connection; the app tries
# again.
resource "aws_iot_ca_certificate" "hub" {
  active                       = true
  allow_auto_registration      = true
  ca_certificate_pem           = var.ca_pem
  verification_certificate_pem = var.verification_pem

  registration_config {
    role_arn = aws_iam_role.jitp.arn
    # Just-in-time provisioning takes only Ref, not Fn::Join: a template
    # that joins strings fails with the formula itself as the thing name.
    template_body = templatefile("${path.module}/jitp.json.tftpl", {
      policy_name = aws_iot_policy.phone.name
    })
  }
}

# Phones: each connects only as its own thing, named by its certificate id
# (the hex SHA-256 of the certificate), so never as the hub, and uses only
# its own sessions' topics.
resource "aws_iot_policy" "phone" {
  name = "home-command-${var.hub_id}-phone"
  # Also read by the tests' fake IoT Core (hub/tests/support/fake_iot.rs).
  policy = jsonencode(jsondecode(templatefile("${path.module}/policies/phone.json.tftpl", local.policy_vars)))
}

# The hub: one connection, every phone's `up`, and replies on `down`.
resource "aws_iot_policy" "hub" {
  name   = "home-command-${var.hub_id}-hub"
  policy = jsonencode(jsondecode(templatefile("${path.module}/policies/hub.json.tftpl", local.policy_vars)))
}

# The hub's certificate is registered here, already active, so it never
# goes through just-in-time provisioning (which would give it the phones'
# policy).
resource "aws_iot_certificate" "hub" {
  active          = true
  certificate_pem = var.hub_relay_cert_pem
  ca_pem          = var.ca_pem

  depends_on = [aws_iot_ca_certificate.hub]
}

resource "aws_iot_thing" "hub" {
  name = local.hub_thing
}

resource "aws_iot_thing_principal_attachment" "hub" {
  thing     = aws_iot_thing.hub.name
  principal = aws_iot_certificate.hub.arn
}

resource "aws_iot_policy_attachment" "hub" {
  policy = aws_iot_policy.hub.name
  target = aws_iot_certificate.hub.arn
}
