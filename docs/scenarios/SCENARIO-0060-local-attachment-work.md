# SCENARIO-0060: Local attachment work is kept

The same attachment changes here and on the server.

- A file changed here is local work: a pull neither overwrites nor removes it, and says so. `--force` takes the server's side. A file confed never wrote is not confed's to remove, whatever its name.
- A file removed here is not downloaded again by a pull: that is how deleting an attachment starts. An attachment that no pull has downloaded yet is not taken for deleted.
- A push does not upload back what the server deleted. It lists what is attached to the page now, which matters most on Data Center, where the push takes the page's new version itself and no later fetch would look.
- A file deleted and attached again under its name is one file here. One deleted before it was ever downloaded is not waited for.
