# What just-in-time provisioning acts as when it registers a phone's
# certificate, makes its thing and attaches the phone policy.
resource "aws_iam_role" "jitp" {
  name = "home-command-${var.hub_id}-jitp"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "iot.amazonaws.com" }
      Action    = "sts:AssumeRole"
    }]
  })
}

resource "aws_iam_role_policy_attachment" "jitp" {
  role       = aws_iam_role.jitp.name
  policy_arn = "arn:aws:iam::aws:policy/service-role/AWSIoTThingsRegistration"
}
