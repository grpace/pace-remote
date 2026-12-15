# Fedora Workstation as the edition installs it, for the Linux lab
# (scripts/linux-lab.sh). The package set is the Workstation edition's own
# environment group; the only additions are the lab's way in: sshd turned
# on with the lab's key, and sudo without a password for the lab's user.
# scripts/linux-lab.sh fills in the @...@ values.
text
url --mirrorlist=https://mirrors.fedoraproject.org/mirrorlist?repo=fedora-@RELEASE@&arch=x86_64
repo --name=updates --mirrorlist=https://mirrors.fedoraproject.org/mirrorlist?repo=updates-released-f@RELEASE@&arch=x86_64
lang en_US.UTF-8
keyboard us
timezone America/Chicago --utc
network --bootproto=dhcp --activate
rootpw --lock
user --name=@USER@ --gecos="@GECOS@" --groups=wheel --iscrypted --password=@PASSWORD_HASH@
zerombr
clearpart --all --initlabel
autopart
bootloader
services --enabled=sshd
# A text install leaves the machine at a console; the edition boots to GDM.
xconfig --startxonboot
poweroff

%packages
@^workstation-product-environment
%end

%post
install -d -m 700 -o @USER@ -g @USER@ /home/@USER@/.ssh
echo '@SSH_KEY@' > /home/@USER@/.ssh/authorized_keys
chown @USER@:@USER@ /home/@USER@/.ssh/authorized_keys
chmod 600 /home/@USER@/.ssh/authorized_keys
restorecon -R /home/@USER@/.ssh
echo '@USER@ ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/90-lab
chmod 440 /etc/sudoers.d/90-lab
# Each machine made from this image gets its own identity at its first
# boot (scripts/linux-lab.sh create).
rm -f /etc/ssh/ssh_host_*
# What scripts/linux-lab.sh looks for on the serial console.
echo PACE-LAB-INSTALLED > /dev/ttyS0
%end
