// voidcast-sign is an offline tool for the media publisher. Studio only needs
// the resulting public key and manifest.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/transfer"
)

func main() {
	if err := run(os.Args[1:], os.Stderr); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		fmt.Fprintln(os.Stderr, "voidcast-sign:", err)
		os.Exit(1)
	}
}

func run(args []string, out io.Writer) error {
	if len(args) == 0 || (args[0] != "keygen" && args[0] != "sign" && args[0] != "verify") {
		fmt.Fprintln(out, "VoidCast v2 media · "+transfer.SignatureAlgorithm)
		fmt.Fprintln(out, "voidcast-sign keygen --private <seed> --public <transfer.pub>")
		fmt.Fprintln(out, "voidcast-sign sign --private <seed> --file <media> --url <https URL> --out <file.voidasset.json>")
		fmt.Fprintln(out, "voidcast-sign verify --public <transfer.pub> --manifest <file.voidasset.json> --file <media>")
		if len(args) > 0 && (args[0] == "--help" || args[0] == "-h") {
			return flag.ErrHelp
		}
		return errors.New("expected keygen, sign or verify")
	}
	fs := flag.NewFlagSet(args[0], flag.ContinueOnError)
	fs.SetOutput(out)
	if args[0] == "verify" {
		public := fs.String("public", "", "trusted v2 transfer.pub")
		manifest := fs.String("manifest", "", "signed .voidasset.json")
		input := fs.String("file", "", "local media to verify offline")
		if err := fs.Parse(args[1:]); err != nil {
			return err
		}
		if *public == "" || *manifest == "" || *input == "" || fs.NArg() != 0 {
			return errors.New("supply --public, --manifest and --file")
		}
		if err := transfer.VerifyLocal(context.Background(), *public, *manifest, *input); err != nil {
			return err
		}
		fmt.Fprintln(out, transfer.SignatureAlgorithm+" signature and local media SHA-256 verified")
		return nil
	}
	private := fs.String("private", "", "path to the publisher-only v2 "+transfer.SignatureAlgorithm+" seed")
	if args[0] == "keygen" {
		public := fs.String("public", "", "new public key path for Studio")
		if err := fs.Parse(args[1:]); err != nil {
			return err
		}
		if *private == "" || *public == "" || fs.NArg() != 0 {
			return errors.New("supply --private and --public")
		}
		return transfer.GenerateKeys(*private, *public)
	}
	input := fs.String("file", "", "local media to hash")
	origin := fs.String("url", "", "HTTPS URL for these exact bytes")
	output := fs.String("out", "", "new .voidasset.json manifest")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	if *private == "" || *input == "" || *origin == "" || *output == "" || fs.NArg() != 0 {
		return errors.New("supply --private, --file, --url and --out")
	}
	return transfer.SignFile(context.Background(), *private, *input, *origin, *output)
}
