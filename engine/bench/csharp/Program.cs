switch (args.FirstOrDefault()) {
    case "oracle": Oracle.Run(args[1..]); break;
    case "mutate": Mutate.Run(args[1..]); break;
    case "names": Names.Run(args[1..]); break;
    default: Console.Error.WriteLine("oracle | mutate | names"); return 1;
}
return 0;
