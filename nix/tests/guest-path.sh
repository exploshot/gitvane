set -eu

for program in uname id ls git; do
  command -v "$program"
done
uname -a >/dev/null
id >/dev/null
ls / >/dev/null
git --version >/dev/null
