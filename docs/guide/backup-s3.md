---
title: Back up to an S3 bucket
description: Send Back up job backups to an S3-compatible bucket (AWS S3, Backblaze B2, Cloudflare R2, MinIO) with an access key, restore one from the bucket, and what it doesn't do.
---

# Back up to an S3 bucket

A Back up job can send its backups to a bucket in object storage that speaks S3: AWS S3, Backblaze B2, Cloudflare R2, Wasabi, or MinIO and Garage on your own server. It signs in with an access key. The rest works as for a folder here (see the `backups` page): the same file names, **Keep**, the passphrase, **Run now** and **Back up now**.

## Set it up

1. In the storage service, make a bucket and an access key for Haruspex. Give the key only this bucket, with permission to list, read, write and delete objects.
2. In the Jobs tab, open the Back up job (or make one with **+ New** → **Back up**).
3. Under **Back up**, set **Save to** to **An S3 bucket**.
4. Fill in **Endpoint**: the service's S3 address, such as `https://s3.eu-west-1.amazonaws.com` for AWS or the endpoint Backblaze, R2 or Wasabi shows for the bucket. MinIO on your network can be `http://`.
5. Fill in **Bucket**, and **Region** if the service needs one (AWS does; empty is `us-east-1`, which most others accept).
6. **Folder in the bucket** is what each backup's name starts with, such as `haruspex`. Leave it empty to keep them at the top of the bucket.
7. Fill in **Access key**, and type **Secret key**. The secret key is kept in the system keychain, not in the job.
8. Click **Test connection**. Haruspex lists the folder, checks it takes a file, and says how many backups are there.
9. Click **Save**.

An S3 job needs no folder here, so **Where & when** shows only **Schedule**. Requests go through the proxy in Settings → Network, when one is set.

## How a backup is sent

The backup streams to the bucket as a multipart upload, in 32 MB parts, so it needs no room on this computer beyond a copy of the database. The backup appears in the bucket only once the upload is whole. A run that fails or is cancelled stops the upload and keeps every older backup. After a backup, the oldest beyond **Keep** are removed from the folder in the bucket; nothing else there is touched, including anything in folders inside it.

## Restore from the bucket

Settings → General → **Backups** lists the backups in the bucket under the job, newest first. Click **Restore…** beside one, type its **Passphrase** if it holds saved secrets, then **Restore and restart**. Haruspex downloads it into its data folder first, so this computer needs room for it, then restarts and restores it as it would a file here (see the `backups` page). The download is removed once the restore has run.

## What it doesn't do

- It doesn't read `~/.aws/credentials`, an AWS profile or a session token: the access key in the job is all it uses, so it runs on a schedule with nobody there.
- It doesn't set a storage class, encryption or object lock on the backups; set those as bucket defaults in the service if you want them.
- A backup can be at most about 320 GB (10,000 parts).
- If a run stops so suddenly that it can't cancel its upload (the computer loses power, say), the parts it sent stay in the bucket until the service clears them. A lifecycle rule that aborts incomplete multipart uploads after a day or two takes care of that.
